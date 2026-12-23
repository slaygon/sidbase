//! The placement map: where each record's programs sit in the shared flat tables, and which
//! authored lane row every cursor inside them names.
//!
//! `hostidx` inverts the arrangement -- a tick into a stream offset. This inverts the synth: a
//! cursor the player holds (`v_waveptr`, `v_pulseptr`, `v_param`, `play.fstep+1`) back into the
//! coordinate the editor speaks, which is a row of one of the song's own lanes. Without it the
//! editor cannot tell "parked" from "walking someone else's rows", and cannot un-merge a table it
//! did not place.
//!
//! Three things make a cursor un-nameable without this map, and all three are the packer's own
//! doing rather than anything the lane says:
//!
//! * the merged wave table is two lanes unrolled over their LCM window, so one merged row can
//!   stand for a run of authored pitch and wave rows, and a delay row can cross from one authored
//!   row to the next while the merged row does not move (`wave.rs`);
//! * a curve program's bytes are not its rows -- a long ramp splits at $7e, a seed row is
//!   prepended, a head row is pushed ahead of a cutoff program, and a SETF sits
//!   in front of a row whose control byte moved;
//! * the pools dedup by content, so two instruments share a base and only the record they were
//!   read under says which lane is being drawn.
//!
//! So the map is keyed by record (`v_snd` is a record index) and every window is that record's
//! own. But `v_snd` is where ownership is looked for, not what decides it -- the windows decide
//! it, and they can only be equal or disjoint, because `Pool::place` appends whole programs and
//! dedups by content. Two properties of the player make the distinction load-bearing rather than
//! pedantic:
//!
//! * **A record with no pulse program does not stop the walker.** `player3.s`'s note init reads
//!   `lda ins_pulse,y / beq .nopulse` and leaves `v_pulseptr` alone, which is GoatTracker's rule
//!   (the width persists) -- so a voice sounding such a record goes on walking the previous
//!   instrument's program, with a live cursor in another record's window. Elsewhere an instrument
//!   without a program seeds its cursor 0; for this class the player deliberately does not.
//! * **`v_instr` and `v_snd` part company on a tie**, and the effect slot is re-seeded from
//!   `v_instr` -- so a vibrato cursor can be another record's while `v_snd` still names the
//!   instrument the note was struck with.
//!
//! Both are facts a window lookup answers exactly, and the partition makes the question have one
//! answer.

use super::curve::Placed;
use super::curve::Row as CRow;
use super::wave::{self, WRow};
use crate::song::Lane;

/// One step of a program as the player walks it: the bytes it occupies (or, in the merged wave
/// table, the one row), the frames it holds for, and the authored lane row each of those frames
/// belongs to.
///
/// `rows` is one entry where every frame of the step is the same authored row -- which is every
/// curve step, since a curve row is a row -- and one entry per frame where the step was built
/// from an expansion that can cross rows (a cutoff table lane, the merged wave table). It is
/// empty where the packer made the bytes itself and no authored row stands behind them.
#[derive(Clone, Debug, Default)]
pub struct Step {
    /// byte offset from the program's base (a row offset in the merged wave table)
    pub off: u16,
    /// bytes the step occupies (1 in the merged wave table)
    pub bytes: u16,
    /// frames the step holds for
    pub frames: u16,
    pub rows: Vec<u16>,
    /// a curve step's walker rows, as (byte offset from the program's base, frames): the
    /// encoder's own record (`Placed::subs`), which is what counts a cursor's frames into its
    /// row. A cutoff table lane's group is the one walker row it was emitted as. Empty in the
    /// merged wave table.
    pub subs: Vec<(u16, u16)>,
}

impl Step {
    /// The authored row this step's frame `k` belongs to.
    pub fn row(&self, k: usize) -> Option<u16> {
        match self.rows.len() {
            0 => None,
            1 => Some(self.rows[0]),
            _ => self.rows.get(k.min(self.rows.len() - 1)).copied(),
        }
    }
}

/// One program placed in one pool.
#[derive(Clone, Debug, Default)]
pub struct Prog {
    /// 1-based cursor of the program's first byte; 0 = the record has no program of this kind
    pub base: u16,
    /// its byte length, terminator included
    pub len: u16,
    /// where this program's rows come from -- one of the song's own lanes, or the packer's own bytes
    pub src: Src,
    /// the cutoff pool's page (`ins_fpg`); 0 for every other kind and for page 0
    pub page: u8,
    /// byte offset of the `$7f`/`$ff` terminator: the "this byte is a jump" mark the flat-table
    /// view draws, and a byte no frame ever rests on
    pub term: u16,
    pub steps: Vec<Step>,
}

/// Where a program's rows come from, which is what decides where a playhead can be drawn.
///
/// The 1.7 controls are a curve generator, and both generators -- the vibrato ramp and the linear
/// sweeps -- write the instrument's own lane in the model (`Song::vib_generate`,
/// `Song::sweep_generate`), so every row a playhead can name is a lane's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Src {
    /// bytes the packer made itself and no curve stands behind: a synthesised pulse `Set` for a
    /// table-less instrument, a prepended seed row. A cursor here names a program and no row,
    /// which is the truth about it.
    #[default]
    Packer,
    /// one of the song's own lanes, by index into `Song::lanes`
    Lane(u16),
}

impl Prog {
    /// The song's own lane this program's rows belong to, where it has one.
    pub fn lane(&self) -> Option<u16> {
        match self.src {
            Src::Lane(l) => Some(l),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.base == 0
    }

    /// Does `cur` (the cursor as the player holds it, 1-based) name a byte of this program?
    /// `page` is the cutoff pool's page, which the player carries in the high bytes of the
    /// walker's own reads (`play.r2+2`, patched at the seize) and which is 0 for every other
    /// kind: the two pages are separate 256-byte tables and a cursor means nothing without it.
    pub fn holds_on(&self, cur: u8, page: u8) -> bool {
        let c = cur as u16;
        self.base != 0 && self.page == page && c >= self.base && c < self.base + self.len
    }

    pub fn holds(&self, cur: u8) -> bool {
        self.holds_on(cur, 0)
    }

    /// The step `cur` names, if it is one of this program's.
    pub fn step(&self, cur: u8) -> Option<&Step> {
        if !self.holds_on(cur, self.page) {
            return None;
        }
        let off = cur as u16 - self.base;
        self.steps.iter().find(|s| off >= s.off && off < s.off + s.bytes)
    }

    /// The authored lane row `cur` names, `k` frames into its step. `None` where the cursor is
    /// not this program's, or is on bytes the packer made itself.
    pub fn row(&self, cur: u8, k: usize) -> Option<u16> {
        self.step(cur)?.row(k)
    }

    /// How many frames into its authored row the walker is, from the cursor and `left` -- the
    /// walker's frames-left counter, 0 on a walker row's first frame and counting down after it.
    /// Counted over the step's emitted rows (`Step::subs`), so a split ramp, a SETF, a carried
    /// nibble and a folded seed each count as what they are. `None` where the cursor names no
    /// row, and where `left` is past the walker row it is on: a glide-prefixed note moves the
    /// instrument without re-seeding the lanes, so that voice is not walking this program.
    pub fn frames_into(&self, cur: u8, left: u8) -> Option<u16> {
        let s = self.step(cur)?;
        s.rows.first()?;
        let off = cur as u16 - self.base;
        let k = s.subs.iter().rposition(|&(o, _)| o <= off)?;
        let before: u16 = s.subs[..k].iter().map(|&(_, n)| n).sum();
        let (n, left) = (s.subs[k].1, left as u16);
        if n > 0 && left > n {
            return None;
        }
        Some(before + if left == 0 || n == 0 { 0 } else { n - left })
    }

    /// Where in `to`, this program as another image packs it, a walker on `cur` goes on. The two are the
    /// same bytes but for where they sit, unless an edit has changed the program itself: then the same
    /// authored row, as far into the bytes it takes, and the program's start where that row is gone.
    pub fn carry(&self, to: &Prog, cur: u8) -> u8 {
        let off = (cur as u16).saturating_sub(self.base);
        if self.len == to.len {
            return (to.base + off) as u8;
        }
        let at = || {
            let s = self.step(cur)?;
            let t = to.steps.iter().find(|t| !t.rows.is_empty() && t.rows.first() == s.rows.first())?;
            let k = s.subs.iter().rposition(|&(o, _)| o <= off).unwrap_or(0);
            Some(t.subs.get(k).or(t.subs.last()).map_or(t.off, |x| x.0))
        };
        (to.base + at().unwrap_or(0)) as u8
    }

    /// The authored row `cur` names and how many frames into that row the walker is, from the
    /// cursor and `left` as `frames_into` takes them. Where a step crosses authored rows -- a
    /// cutoff table lane's run of steps with one slope, which the encoder emits as one Ramp --
    /// it is the row the walker's frame came from, not the step's first.
    pub fn row_into(&self, cur: u8, left: u8) -> (Option<u16>, Option<u16>) {
        let Some(s) = self.step(cur) else { return (None, None) };
        let Some(k) = self.frames_into(cur, left) else { return (s.row(0), None) };
        if s.rows.len() < 2 {
            return (s.row(k as usize), Some(k));
        }
        let k = (k as usize).min(s.rows.len() - 1);
        let first = s.rows.iter().position(|&r| r == s.rows[k]).unwrap_or(k);
        (Some(s.rows[k]), Some((k - first) as u16))
    }
}

/// The merged wave table's placement: one program, two lanes.
#[derive(Clone, Debug, Default)]
pub struct WaveProg {
    /// 1-based row of the program's first row in `wtab_l`/`wtab_r`; 0 = none
    pub base: u16,
    /// its length in rows, the `$ff` terminator included
    pub len: u16,
    pub pitch_lane: u16,
    pub wave_lane: u16,
    /// per merged row (`off` counts from `base`), the authored pitch and wave rows its frames
    /// belong to. A delay row holds for `L + 1` frames and the authored rows advance under it,
    /// which is why the frame index (`v_wavetime`) is part of the coordinate.
    ///
    /// Two asymmetries inside one row, both `encode_wave`'s and neither obvious:
    /// * **L belongs to the whole row and R to its last frame.** A row is emitted at the frame
    ///   something changed, and the frames before it are the delay it carries -- so the waveform
    ///   is constant across the row while the note column fires once, at the end. A caller asking
    ///   "which pitch row does this row's note column come from" wants `frames - 1`, not the
    ///   frame the cursor is on.
    /// * **A row carries the waveform only where it changed**, and the value it changed from is
    ///   the instrument's `firstwave` column, published by the note init -- which an authored
    ///   `instr_fw` can set to something the wave lane never says (`ins_fw` $08 over a lane whose
    ///   first row is $10, say). So until a row of the program carries a waveform, `v_wave`
    ///   is the init's byte and the lane's row does not describe it; and a program entered by a
    ///   `CMD_RPT` re-point, or one a voice is still walking after moving to a record that has
    ///   none, never ran an init of its own at all.
    pub steps: Vec<(Step, Step)>,
    /// The first frame no row covers, where the table stops -- its last row jumps nowhere because
    /// the lanes' walk is constant from there (`merge_wave`) -- and 0 where it loops; with the two
    /// lanes' own walks, which go on past it (`walk_past_stop`).
    stop: usize,
    walks: (Option<Walk>, Option<Walk>),
}

impl WaveProg {
    pub fn is_empty(&self) -> bool {
        self.base == 0
    }

    pub fn holds(&self, ptr: u8) -> bool {
        let p = ptr as u16;
        self.base != 0 && p >= self.base && p < self.base + self.len
    }

    /// The authored (pitch row, wave row) the lanes' own walk stands on `n` frames after the
    /// walker parked at the table's stop: the player has nothing left to change, but the
    /// composer's lanes go on step by step and round their loop, and the lane view draws their
    /// head there. None where the table loops, and the walker never parks.
    pub fn walk_past_stop(&self, n: usize) -> Option<(Option<u16>, Option<u16>)> {
        let f = self.stop + n;
        (self.stop != 0).then(|| (self.walks.0.as_ref().map(|w| w.at(f)), self.walks.1.as_ref().map(|w| w.at(f))))
    }

    /// The authored (pitch row, wave row) the cursor pair names. `time` is `v_wavetime`, which
    /// counts up from 0 through a delay row's frames.
    pub fn rows(&self, ptr: u8, time: u8) -> Option<(Option<u16>, Option<u16>)> {
        let (p, w) = self.step(ptr)?;
        Some((p.row(time as usize), w.row(time as usize)))
    }

    pub fn step(&self, ptr: u8) -> Option<&(Step, Step)> {
        if !self.holds(ptr) {
            return None;
        }
        self.steps.get((ptr as u16 - self.base) as usize)
    }

    /// `Prog::carry` for the merged table, whose rows are a pair of authored ones.
    pub fn carry(&self, to: &WaveProg, ptr: u8) -> u8 {
        let off = (ptr as u16).saturating_sub(self.base);
        if self.len == to.len {
            return (to.base + off) as u8;
        }
        let first = |(p, w): &(Step, Step)| (p.rows.first().copied(), w.rows.first().copied());
        let at = self.step(ptr).and_then(|s| to.steps.iter().position(|t| first(t) == first(s)));
        (to.base + at.unwrap_or(0) as u16) as u8
    }

    /// The authored pitch row this merged row's note column came from -- its last frame's, not
    /// the one the cursor is standing on.
    pub fn note_row(&self, ptr: u8) -> Option<u16> {
        let (p, _) = self.step(ptr)?;
        p.row(p.frames.saturating_sub(1) as usize)
    }
}

/// Everything one record's programs are placed at.
#[derive(Clone, Debug, Default)]
pub struct RecPlace {
    /// the song's instrument this record was cut from (a record is an instrument, possibly a
    /// folded variant of one -- `records.txt`'s second column)
    pub instr: u8,
    /// what a command folded into it gives in place of the instrument's own; None on the instrument's record
    pub(crate) ovr: Option<super::Ovr>,
    pub wave: WaveProg,
    pub pulse: Prog,
    /// the vibrato curve, `fx = 5` only: fx 1/4/7 put the Vibrato's rate in `v_param` and fx 2/3/6 a
    /// speed-table index, and there is no program to walk
    pub vib: Prog,
    pub filt: Prog,
    /// the arp program (`song::ARP_SLOT`): a second pitch program on its own cursor, which only
    /// an SF2 import binds. Empty (`base == 0`) on every record that has none.
    pub arp: Prog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pulse,
    Vib,
    Filt,
    Arp,
}

/// Which placement a live cursor turned out to be in. The overlay draws the head on the lane
/// `Prog.lane` names either way; this says whether it is the sounding instrument's own program,
/// which is what decides whether the head is drawn as the voice's or as a borrowed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// the sounding record's own program
    Sounding,
    /// another record's, which the player is legitimately still walking (the two properties in
    /// this module's header); the index is that record
    Record(usize),
    /// a program a command placed (`CMD_VIBRATO`, `CMD_RPT`); the index is into `cmd_curve`
    Command(usize),
}

/// The whole map. `recs` is indexed by record, which is what `v_snd` holds.
#[derive(Clone, Debug, Default)]
pub struct PlaceMap {
    pub recs: Vec<RecPlace>,
    /// merged wave programs no record names: the re-point commands' (`CMD_RPT`) own lanes
    pub cmd_wave: Vec<WaveProg>,
    /// curve programs no record names: `CMD_VIBRATO`, `CMD_CUTOFF` and the folded variants'
    /// vibrato overrides. Without these a cursor outside the sounding record's window has no
    /// answer at all.
    pub cmd_curve: Vec<(Kind, Prog)>,
}

impl PlaceMap {
    pub fn of(&self, kind: Kind, rec: usize) -> Option<&Prog> {
        self.recs.get(rec).map(|r| match kind {
            Kind::Pulse => &r.pulse,
            Kind::Vib => &r.vib,
            Kind::Filt => &r.filt,
            Kind::Arp => &r.arp,
        })
    }

    /// Whose program `cur` is in, for one kind: the sounding record's own first, then every other
    /// record's and every command-placed one. `None` = no program holds it, which for a cursor of
    /// 0 is "parked" and otherwise is a defect in this map.
    ///
    /// The search past the sounding record is not a fallback that guesses: the windows partition
    /// the pool, so at most one program holds a given cursor and the answer is unique. Where
    /// several records share a window the pool deduped identical bytes, so they name the same
    /// rows and only the lane slot can differ -- the first is returned and the rest are the same
    /// program by construction.
    pub fn owner(&self, kind: Kind, rec: usize, cur: u8, page: u8) -> Option<(Owner, &Prog)> {
        self.holding(kind, rec, cur, page).next()
    }

    /// `owner`, then the rest: every program of these bytes, in the same order.
    fn holding(&self, kind: Kind, rec: usize, cur: u8, page: u8) -> impl Iterator<Item = (Owner, &Prog)> {
        let own = self.of(kind, rec).map(|p| (Owner::Sounding, p));
        let recs = (0..self.recs.len()).filter_map(move |i| Some((Owner::Record(i), self.of(kind, i)?)));
        let cmds = self.cmd_curve.iter().enumerate().filter(move |(_, (k, _))| *k == kind).map(|(i, (_, p))| (Owner::Command(i), p));
        own.into_iter().chain(recs).chain(cmds).filter(move |(_, p)| cur != 0 && p.holds_on(cur, page))
    }

    /// The program `cur` is in and the same one in `new`, another image's map, where it has one: made of the
    /// same lane. Two lanes alike share their bytes and their place, and either will do. `rec` is the
    /// sounding record here, and `now` there.
    pub fn both<'a>(&'a self, new: &'a PlaceMap, kind: Kind, (rec, now): (usize, usize), cur: u8, page: u8) -> Option<(&'a Prog, &'a Prog)> {
        self.holding(kind, rec, cur, page).find_map(|(_, p)| Some((p, new.made_of(kind, now, p.src)?)))
    }

    /// The program made of `src` here: the sounding record's own, else any other's, else a command's.
    fn made_of(&self, kind: Kind, rec: usize, src: Src) -> Option<&Prog> {
        let all = (0..self.recs.len()).filter_map(|r| self.of(kind, r));
        self.of(kind, rec).into_iter().chain(all)
            .chain(self.cmd_curve.iter().filter(|(k, _)| *k == kind).map(|(_, p)| p))
            .find(|p| !p.is_empty() && p.src == src)
    }

    /// The row a playhead names, as a curve row, from one of the song's own lanes.
    pub fn row_at(&self, song: &crate::song::Song, src: Src, row: u16) -> Option<CRow> {
        match src {
            Src::Packer => None,
            Src::Lane(l) => song.lanes.get(l as usize)?.rows.get(row as usize).map(|&r| CRow::from(r)),
        }
    }

    /// How many rows the source of a program has, or `None` where the packer made its bytes.
    pub fn rows_in(&self, song: &crate::song::Song, src: Src) -> Option<usize> {
        match src {
            Src::Packer => None,
            Src::Lane(l) => song.lanes.get(l as usize).map(|l| if l.rows.is_empty() { l.data.len() } else { l.rows.len() }),
        }
    }

    /// The merged wave program `ptr` is in: the sounding record's, else any other's, else a
    /// re-point's. The same partition argument as `owner`.
    pub fn wave_owner(&self, rec: usize, ptr: u8) -> Option<(Owner, &WaveProg)> {
        self.wave_holding(rec, ptr).next()
    }

    fn wave_holding(&self, rec: usize, ptr: u8) -> impl Iterator<Item = (Owner, &WaveProg)> {
        let own = self.recs.get(rec).map(|r| (Owner::Sounding, &r.wave));
        let recs = self.recs.iter().enumerate().map(|(i, r)| (Owner::Record(i), &r.wave));
        let cmds = self.cmd_wave.iter().enumerate().map(|(i, w)| (Owner::Command(i), w));
        own.into_iter().chain(recs).chain(cmds).filter(move |(_, w)| ptr != 0 && w.holds(ptr))
    }

    /// `both` for the merged wave programs.
    pub fn wave_both<'a>(&'a self, new: &'a PlaceMap, (rec, now): (usize, usize), ptr: u8) -> Option<(&'a WaveProg, &'a WaveProg)> {
        self.wave_holding(rec, ptr).find_map(|(_, w)| Some((w, new.wave_made_of(now, w.pitch_lane, w.wave_lane)?)))
    }

    /// `made_of` for the merged wave programs, each made of a pitch lane and a waveform lane.
    fn wave_made_of(&self, rec: usize, pitch: u16, wave: u16) -> Option<&WaveProg> {
        self.recs.get(rec).into_iter().chain(&self.recs).map(|r| &r.wave).chain(&self.cmd_wave)
            .find(|w| !w.is_empty() && (w.pitch_lane, w.wave_lane) == (pitch, wave))
    }
}

/// A curve program's steps: one per emitted row, spanning from its own first byte to the next
/// row's (so a SETF prefix stays inside the row that owns it), each naming the authored row it
/// came from. Emitted rather than authored, because the two are not 1:1 and stating the map that
/// way is what makes a folded seed's two rows both belong to row 0 without a rule about it.
/// Bytes before the first row belong to no row -- the head the cutoff seed pushes.
fn curve_steps(pl: &Placed) -> Vec<Step> {
    // The head the cutoff seed pushes ahead of the program (`Seed::Head`'s `[$00 fv0]`,
    // `Seed::Hold`'s one-frame zero ramp) is a row the walker rests on -- it is where the seize
    // points -- and no lane authored it. It is a step with no row rather than no step at all:
    // "the packer put this here" is an answer the overlay can draw, and "no step" is not.
    let head = |first: usize| -> Vec<Step> {
        if first == 0 { Vec::new() } else { vec![Step { off: 0, bytes: first as u16, frames: 1, rows: Vec::new(), subs: Vec::new() }] }
    };
    if !pl.groups.is_empty() {
        // a cutoff table lane: the encoder emitted groups over expanded frames, and one group can
        // cross authored rows
        return head(pl.groups[0].0).into_iter().chain(pl
            .groups
            .iter()
            .enumerate()
            .map(|(g, &(off, first, frames))| {
                let end = pl.groups.get(g + 1).map(|x| x.0).unwrap_or(pl.term);
                let rows: Vec<u16> = (first..first + frames).map(|f| pl.frame_row[f]).collect();
                let uniform = rows.iter().all(|&r| r == rows[0]);
                // A group is one walker row (a Set, or a Ramp of at most $7e frames), its SETF
                // prefix included, so its frames are counted the way a curve row's are.
                Step {
                    off: off as u16,
                    bytes: (end - off) as u16,
                    frames: frames as u16,
                    rows: if uniform { vec![rows[0]] } else { rows },
                    subs: vec![(off as u16, frames as u16)],
                }
            }))
            .collect();
    }
    head(pl.offs.first().copied().unwrap_or(0)).into_iter().chain(pl.offs
        .iter()
        .enumerate()
        .map(|(e, &off)| {
            let end = pl.offs.get(e + 1).copied().unwrap_or(pl.term);
            Step {
                off: off as u16,
                bytes: end.saturating_sub(off) as u16,
                frames: 0,
                rows: pl.row_of.get(e).copied().flatten().into_iter().collect(),
                subs: pl.subs.iter().filter(|&&(o, _)| o >= off && o < end).map(|&(o, n)| (o as u16, n as u16)).collect(),
            }
        }))
        .collect()
}

/// One placed curve program as the map carries it.
pub fn prog(pl: &Placed, src: Src) -> Prog {
    Prog { base: pl.base as u16, len: pl.len as u16, src, page: pl.page, term: pl.term as u16,
           steps: curve_steps(pl) }
}

/// The frames of `lane_walk`, as absolute authored rows: frame `f` of the merged program.
#[derive(Clone, Debug, Default)]
struct Walk {
    pre: Vec<usize>,
    lp: Vec<usize>,
}

impl Walk {
    fn of(l: Option<&Lane>) -> Result<Option<Walk>, String> {
        let Some(l) = l else { return Ok(None) };
        Ok(wave::lane_walk(l)?.map(|(pre, lp)| Walk { pre, lp }))
    }

    fn at(&self, f: usize) -> u16 {
        if f < self.pre.len() {
            self.pre[f] as u16
        } else {
            self.lp[(f - self.pre.len()) % self.lp.len()] as u16
        }
    }
}

/// The merged wave table's un-map for one record: which authored pitch and wave rows each merged
/// row's frames came from.
///
/// The rows cover frames 1.. contiguously (frame 0 is the note-init frame, whose wave byte is the
/// instrument's `firstwave` and which no row stands for), and a row holds for `L + 1` frames when
/// `L` is a delay and one frame otherwise -- which is `encode_wave`'s own accounting read back
/// off the emitted table rather than restated. Lap two reads the same rows and lands on the same
/// authored rows, because the merge window is the two lanes' LCM and the loop is never entered
/// before both lanes' own walks repeat (`wave::walk_floor`).
pub fn wave_prog(
    rows: &[WRow], base: usize, pitch: Option<&Lane>, wavel: Option<&Lane>, pitch_lane: u16, wave_lane: u16,
) -> Result<WaveProg, String> {
    let (pw, ww) = (Walk::of(pitch)?, Walk::of(wavel)?);
    let mut steps: Vec<(Step, Step)> = Vec::new();
    let mut f = 1usize;
    let mut stop = 0usize;
    for (k, &(l, r)) in rows.iter().enumerate() {
        if l == 0xff {
            // the terminator: no frame rests on it, and it is the last row -- a jump to 0 stops
            steps.push((Step::default(), Step::default()));
            if r == 0 {
                stop = f;
            }
            break;
        }
        let n = if l < 0x10 { l as usize + 1 } else { 1 };
        let one = |w: &Option<Walk>| -> Step {
            let Some(w) = w else { return Step { off: k as u16, bytes: 1, frames: n as u16, rows: Vec::new(), subs: Vec::new() } };
            let rs: Vec<u16> = (f..f + n).map(|x| w.at(x)).collect();
            let uniform = rs.iter().all(|&r| r == rs[0]);
            Step { off: k as u16, bytes: 1, frames: n as u16, rows: if uniform { vec![rs[0]] } else { rs }, subs: Vec::new() }
        };
        steps.push((one(&pw), one(&ww)));
        f += n;
    }
    Ok(WaveProg { base: base as u16, len: rows.len() as u16, pitch_lane, wave_lane, steps, stop, walks: (pw, ww) })
}
