//! The preview image, built in process: `pack3`'s blob plus the player assembled around it.
//!
//! One image per edit: `c2` assembles `player3.s` in 2.75 s and `pack3` lowers a song in 3 ms, so
//! an editor that rebuilds per edit cannot have c2 on that path. `player3.flat.s` -- the
//! pre-expanded intermediate `tools/preexpand.py --profile player3` generates, which assembles to
//! c2's own image byte for byte -- is embedded here and assembled by `asm6502` instead.
//!
//! Two assemblies, not one, and neither is a guess:
//!   1. with the section addresses from `Packed::binds`, to learn where the command handlers
//!      landed (`cmd_lo`/`cmd_hi` carry their 16-bit addresses), and
//!   2. nothing -- the blob's bytes change, its sizes do not, so the body from pass 1 stands and
//!      only the blob is rebuilt with the handler addresses filled in.
use crate::asm6502;
use crate::song::Song;

/// `player3.flat.s`, embedded. Building a preview needs no player source tree and no assembler
/// on the machine.
///
/// Public so a caller can derive the axis universe from the names this source branches on:
/// reading the file a second time from a path is how two copies drift.
pub fn flat3() -> &'static str {
    include_str!("../../../../player/c2/player3.flat.s")
}

/// The player's zero-page symbol class: the two bytes sit at `$fc/$fd`, GT's `mt_temp1/2`, and
/// `player3.s` reaches them through the one name `ZP` -- so an export moves
/// them with one binding (`Opts::zp`).
const ZP: &str = "ZP";

#[derive(Clone)]
pub struct Image3 {
    /// The whole 64 K address space, with the player body and the blob written into it. The
    /// caller copies it into the machine's RAM; the state region is untouched (the player clears
    /// it at `init`), which is what lets an image swap keep a sounding note alive.
    pub ram: Vec<u8>,
    pub player_addr: u16,
    pub blob_addr: u16,
    /// Last address the player body occupies, exclusive -- `code_end`.
    pub code_end: u16,
    /// The blob as it was written, so a caller can compare it with the c2 build's `blob.bin`.
    pub blob: Vec<u8>,
    pub sym: std::collections::HashMap<String, u16>,
    /// The zero-page span the assembler derived from the bytes it emitted, not the span the `ZP`
    /// binding names: `asm6502::Image::zp`'s own reason for existing, and what the raw export's
    /// manifest must report. `None` for an image that addresses none.
    pub zp: Option<(u16, u16)>,
    pub packed: super::Packed,
}

impl Image3 {
    pub fn sym(&self, name: &str) -> Option<u16> {
        self.sym.get(name).copied()
    }

    /// Where a fresh copy of the image is called first: under `FREQ_GEN` the generator, which
    /// fills in the table the blob ships as zeros and goes on to `init`; `init` otherwise. Every
    /// call after the first is `init`'s.
    pub fn first_init(&self) -> Result<u16, String> {
        let name = if self.packed.freq_gen { "freq_gen" } else { "init" };
        self.sym(name).ok_or_else(|| format!("the player has no `{name}`"))
    }

    /// One past the image's last byte: the blob's end, or the generator's where it lies past it.
    pub fn end(&self) -> u16 {
        let blob = self.blob_addr + self.blob.len() as u16;
        self.sym("gen_end").map_or(blob, |g| g.max(blob))
    }
}

/// Lower `song` -- climbing the packer's retry ladder, exactly as the exporter does -- and
/// assemble the player around it at `player_addr`.
pub fn build(song: &Song, o: &super::Opts, player_addr: u16) -> Result<Image3, String> {
    build_caps(song, o, player_addr, &mut None)
}

/// `build`, reporting the packer's caps whether or not it refuses: the editor's caps
/// view reads them, and the song that most needs it is the one this returns `Err` for.
pub fn build_caps(
    song: &Song,
    o: &super::Opts,
    player_addr: u16,
    caps: &mut Option<super::Caps>,
) -> Result<Image3, String> {
    let mut o = o.clone();
    let mut packed = super::lower_ladder_caps(song, &mut o, &mut |_| {}, caps)?;
    // CMD_BND, exact: a bend line's rate is its distance over the effect calls it
    // gets, and which frames run the effect is the player's to say -- not the tick's own under
    // RT_SKIP 1, not the fetch frame before every event, none of a hard restart's window, none a
    // note's wave rows set the frequency on. So a song with lines is lowered once more with every
    // line crawling one unit a call, that image is played, the calls each line moved on are
    // counted, and the song is lowered again rated by them. Which frames those are does not depend
    // on the layout, so every candidate an export tries measures the same.
    if o.exact_bends && !o.bend_probe && o.bend_frames.is_none() && !packed.bend_spans.is_empty() {
        if let Some((_, p)) = lower_measured(song, &o, player_addr, caps)? {
            packed = p;
        }
    }
    assemble(packed, player_addr)
}

/// Measure the song's bend lines into `o.bend_frames`, once, for a caller that builds more than one
/// image of it: an export's layout search builds a candidate per pad, each of which would otherwise
/// measure again -- two lowerings, an assembly and a pass of the song apiece -- to the same counts,
/// and `labels_lenient`, which lowers without building, predicts its labels from the same rates as
/// the builds it predicts. No output depends on it: an optimization, which the search pays for.
/// Where the measured rates do not fit, `exact_bends` goes off instead, as `build_caps` would.
pub fn measure_into(song: &Song, o: &mut super::Opts, player_addr: u16) -> Result<(), String> {
    if !o.exact_bends || o.bend_probe || o.bend_frames.is_some() {
        return Ok(());
    }
    let packed = super::lower_ladder_caps(song, &mut o.clone(), &mut |_| {}, &mut None)?;
    if !packed.bend_spans.is_empty() {
        match lower_measured(song, o, player_addr, &mut None)? {
            Some((om, _)) => o.bend_frames = om.bend_frames,
            None => o.exact_bends = false,
        }
    }
    Ok(())
}

/// The song lowered with its bend lines rated by `measure_bends`, and the options that did it --
/// or `None` where the song's tables cannot hold those rates: measured, lines the estimate rated
/// alike can want different rates, and each is a speed-table entry and a command row. The
/// estimate's image stands then, since a song the estimate packs is never refused for measuring
/// its lines; `caps` is written only with the measured lowering that is used.
fn lower_measured(song: &Song, o: &super::Opts, player_addr: u16, caps: &mut Option<super::Caps>)
                  -> Result<Option<(super::Opts, super::Packed)>, String> {
    let mut om = o.clone();
    om.bend_frames = Some(std::sync::Arc::new(measure_bends(song, o, player_addr)?));
    let mut cm = None;
    Ok(super::lower_ladder_caps(song, &mut om, &mut |_| {}, &mut cm).ok().map(|p| {
        *caps = cm;
        (om, p)
    }))
}

/// The effect calls each bend line gets, and the frequency the voice is on when it first moves,
/// keyed (voice, the tick it leaves): a probe image, every line rated one unit a call, played up
/// to the last line's end. A line moves on every call the player runs its effect on, and crawling
/// it cannot land before its span is out -- unless its distance is under the calls it gets, where
/// the count stops at the distance and the rate is one unit a call either way. A line the pass
/// does not reach keeps the rate the tick lengths give. The frequency is the probe's, so it is the
/// song's only where no line before it on the note has crawled. Where a note's wave row sets the
/// line's own start after the line has moved, both are taken again from that frame.
fn measure_bends(song: &Song, o: &super::Opts, player_addr: u16) -> Result<super::bend::Measured, String> {
    let mut op = o.clone();
    op.bend_probe = true;
    let packed = super::lower_ladder_caps(song, &mut op, &mut |_| {}, &mut None)?;
    let spans = packed.bend_spans.clone();
    let img = assemble(packed, player_addr)?;
    // The bend line's own effect number: after every other entry in the dispatch table.
    let slot = img.sym("fxtbl_bend").zip(img.sym("fxtbl")).map(|(b, t)| b.wrapping_sub(t) as u8).ok_or("the probe image has no bend line")?;
    let mut m = crate::edpack3::Preview::new(img)?;
    m.init();
    let end = spans.iter().map(|s| s.to).max().unwrap_or(0);
    let pass = crate::slides::Pass::run(&mut m, end, false).ok_or("the probe image has no effect code")?;
    let first = pass.first();
    let calls = song.params.tempo_calls() as u64;
    let mut out = std::collections::HashMap::new();
    for s in &spans {
        let Some(&a) = first.get(&s.from) else { continue };
        // A line landing by the tick the pass stops at -- the last line's, or the song's wrap --
        // ends where the pass does.
        let Some(b) = first.get(&s.to).copied().or_else(|| first.contains_key(&(s.to - 1)).then_some(pass.tick_of.len())) else { continue };
        let (fq, v) = (s.fq as i64, s.v);
        let (mut n, mut start) = (0u64, None);
        for f in a..b {
            let (p, q) = (pass.freq[f.saturating_sub(1)][v] as i64, pass.freq[f][v] as i64);
            // on the line's calls: the slot is the line's before the frame or after it (the frame
            // it is armed on, the frame it lands on)
            if pass.slot[f][v] != slot && pass.slot[f.saturating_sub(1)][v] != slot {
                continue;
            }
            if (q - p).unsigned_abs() <= calls {
                if q != p {
                    start.get_or_insert(p as u16);
                }
                n += (q - p).unsigned_abs();
            } else if (q - fq).unsigned_abs() <= calls {
                // a note's wave row set the line's starting pitch this frame, and under VIB_OFFSET
                // the effect moved on from it in the same frame. It writes over whatever the line
                // moved by before it, off a row that holds another pitch first (a click's fixed
                // one), so the line leaves from here, on the calls from here on.
                start = Some(fq as u16);
                n = (q - fq).unsigned_abs();
            }
        }
        out.insert((v, s.from), (n.min(u32::MAX as u64) as u32, start));
    }
    Ok(out)
}

/// `build_packed`, climbing the blob ladder below.
fn assemble(packed: super::Packed, player_addr: u16) -> Result<Image3, String> {
    // The blob ladder, which `build_packed` leaves to its caller: a song whose set of code paths
    // makes the player longer than the gap runs into its own blob, and is packed again one page
    // up. Without it such a song refuses to preview, for a reason that is not the song's and that
    // a composer can do nothing about. A page at a time, up to a page past the biggest gap any set
    // of code paths needs.
    //
    // It cannot move a song that builds at the first address: the loop is entered only by the
    // error, and the first attempt is the address given.
    let mut packed = packed;
    for _ in 0..8 {
        match build_packed(packed.clone(), player_addr) {
            // Matched on the phrase, not the prefix: the player asserts this itself
            // (`player3.s`'s own `.assert`), so the message that actually arrives is the
            // assembler's -- "asm6502 line 1772: assertion failed: the player runs into the blob"
            // -- and `build_packed`'s later check, with the two addresses in it, is only reached
            // when the assert is not compiled in. A prefix match would catch neither, silently:
            // the ladder would run eight times and return the same refusal.
            Err(e) if e.contains("runs into the blob") => {
                packed.blob_addr = packed.blob_addr.saturating_add(0x100);
            }
            other => return other,
        }
    }
    build_packed(packed, player_addr)
}

/// Where the labels fall under `o`, whether or not the player's layout asserts accept it, and the
/// asserts that did not. The compact layout asks this once, at `CMD_PAD` 0: everything past the
/// pad moves with it byte for byte, so the pad a page rule needs is arithmetic on these addresses
/// and the assembler is asked again only to confirm it.
pub fn labels_lenient(song: &Song, o: &super::Opts, player_addr: u16) -> Result<(Vec<(String, u16)>, Vec<String>), String> {
    let mut o = o.clone();
    let packed = super::lower_ladder_caps(song, &mut o, &mut |_| {}, &mut None)?;
    let binds = packed.binds(player_addr)?;
    let (img, failed) = asm6502::assemble_zp_lenient(flat3(), &binds, &[ZP.to_string()])?;
    Ok((img.syms, failed))
}

/// The same, from an already-lowered song: the editor lowers once and may build at more than one
/// address (the layout check below is the only thing that can send it round again).
pub fn build_packed(packed: super::Packed, player_addr: u16) -> Result<Image3, String> {
    build_packed_over(packed, player_addr, &[], &[])
}

/// `build_packed` with the axis `#define`s overridden: `on` names axes to define at 1 that this
/// song's lowering did not bind, `off` names axes to drop that it did. A name in neither list is
/// whatever the lowering said, so both lists empty is `build_packed` to the byte.
///
/// It touches nothing the packer decides -- the blob is the one the lowering produced, and only
/// the list `Packed::binds` hands the assembler changes. That is the whole point: an A/B through
/// this is the code path's code and nothing else, where re-lowering with a different axis set
/// would move the data too and the comparison would be of two songs.
pub fn build_packed_over(
    packed: super::Packed,
    player_addr: u16,
    on: &[String],
    off: &[String],
) -> Result<Image3, String> {
    let mut binds = packed.binds(player_addr)?;
    binds.retain(|(n, _)| !off.iter().any(|d| d == n));
    for n in on {
        if !binds.iter().any(|(b, _)| b == n) {
            binds.push((n.clone(), 1));
        }
    }
    // GOC_FLAT=path: assemble that file in place of the embedded player -- a song's specialised
    // copy of player3.flat.s
    let over = std::env::var("GOC_FLAT").ok().map(|p| std::fs::read_to_string(&p).map_err(|e| format!("GOC_FLAT {p}: {e}")));
    let src = match &over {
        Some(r) => r.as_deref().map_err(|e| e.clone())?,
        None => flat3(),
    };
    let img = asm6502::assemble_zp(src, &binds, &[ZP.to_string()])?;

    let code_end = img
        .syms
        .iter()
        .find(|(n, _)| n == "code_end")
        .map(|(_, a)| *a)
        .ok_or("player3.flat.s produced no `code_end`")?;
    // The check `player3.s` makes in c2's own C++, made here too: a song whose set of code paths
    // makes the player longer than the gap runs into its own blob. The caller answers it by
    // packing again one page up (`assemble`'s ladder), so this is an error with the numbers in
    // it, not a panic.
    if code_end > packed.blob_addr {
        return Err(format!(
            "the player runs into the blob: code_end=${code_end:04x} BLOB_ADDR=${:04x}",
            packed.blob_addr
        ));
    }

    let mut sym = std::collections::HashMap::new();
    for (n, a) in &img.syms {
        sym.insert(n.clone(), *a);
    }
    // NDL re-points play's plain-frame branch at `.ndlp` (`ndl_tick`), an offset the patch takes
    // `& 255` with no reach check of its own: past 127 it would branch backwards into the reload
    if let (Some(&b), Some(&t)) = (sym.get("play.bplop"), sym.get("play.ndlp")) {
        if t > b + 2 + 127 {
            return Err(format!("play.ndlp is {} bytes past play.bplop's reach", t - (b + 2 + 127)));
        }
    }
    // Pass 2 in the header's sense: the command table carries the handlers' addresses, which only
    // exist once the body is assembled. Section sizes do not depend on them, so the body stands.
    let handlers: std::collections::HashMap<u8, u16> = (0u8..super::CMD_NAMES.len() as u8)
        .filter_map(|op| super::handler(op).and_then(|h| sym.get(h).map(|a| (op, *a))))
        .collect();
    let secs = packed.sections(Some(&handlers));

    let mut ram = vec![0u8; 0x10000];
    let load = img.load as usize;
    ram[load..load + img.prg.len() - 2].copy_from_slice(&img.prg[2..]);

    let base = packed.blob_addr as usize;
    let end = secs.iter().map(|s| s.off + s.bytes.len()).max().unwrap_or(0);
    let mut blob = vec![0u8; end];
    for s in &secs {
        blob[s.off..s.off + s.bytes.len()].copy_from_slice(&s.bytes);
    }
    if base + blob.len() > 0x10000 {
        return Err(format!("the blob runs past $ffff: {} bytes at ${base:04x}", blob.len()));
    }
    // c2 makes this check beside the blob it includes, which the body assembled here leaves out.
    // Worded apart from the code's own overlap, which `assemble`'s ladder answers by moving the blob.
    if let Some(&g) = sym.get("freq_gen") {
        if (g as usize) < base + blob.len() {
            return Err(format!("the frequency table's generator is not past the blob: GEN_ADDR=${g:04x} blob_end=${:04x}",
                               base + blob.len()));
        }
    }
    ram[base..base + blob.len()].copy_from_slice(&blob);

    Ok(Image3 { ram, player_addr, blob_addr: packed.blob_addr, code_end, blob, sym, zp: img.zp, packed })
}
