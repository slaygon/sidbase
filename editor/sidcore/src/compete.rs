//! Competing commands: two that write the same player state on one tick, so one of them is data and
//! raster time spent on nothing the song plays. Competing commands may not be added, and what
//! competes is decided by the player's state, not the opcode. What each writes is
//! read off its handler in `player3.s`'s `cmd_page`, and the order a tick's writers run in off the
//! player and `pack3::lower`: voices 1, 2, 3; on a voice, a note's velocity with its init, then the
//! lanes' events -- the global lane's on voice 1, first -- then the clip's command. The editor
//! refuses a gesture that would add a rival and marks the pairs a song already holds.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::cmds;
use crate::song::Song;

/// A piece of player state a command writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// TMP and SWG: the tick's frame table and its length (`c_tempo`, `c_swing`).
    Tempo,
    /// VOL (`c_vol`).
    Volume,
    /// CTO, from any lane (`c_cutoff`).
    Cutoff,
    /// FLT and FRT: the filter's control byte and the routing kept for its program (`c_filter`,
    /// `c_frout`).
    Routing,
    /// RPT's filter program, and FLT with no routing, which stops it (`c_rpf`, `c_filter`).
    FilterProgram,
    /// MRK (`c_mark`).
    Mark,
    /// ADS and AD.: the attack and decay register.
    Ad,
    /// ADS and SR., and a note's velocity, which the init writes into it and a command after the
    /// init writes over.
    Sr,
    /// FX., VIB, VBC and a bend point: the voice's one effect slot.
    Effect,
    /// RPT's waveform program (`c_fxp`).
    WaveProgram,
    /// RPT's pulse program (`c_rpp`).
    PulseProgram,
    /// ARP: the voice's arpeggio, and under Sticky ARP its selection (`c_arp`, `c_arpm`).
    Arpeggio,
    /// NST: the voice's switches, each on its own (`v_nst`).
    PulseStart,
    CutoffStart,
    HardRestart,
    Reattack,
}

impl State {
    /// One for the whole song, whichever voice writes it.
    pub fn global(self) -> bool {
        matches!(self, State::Tempo | State::Volume | State::Cutoff | State::Routing | State::FilterProgram)
    }

    /// What a composer calls it.
    pub fn name(self) -> &'static str {
        match self {
            State::Tempo => "the tempo",
            State::Volume => "the volume",
            State::Cutoff => "the filter's cutoff",
            State::Routing => "the filter's routing",
            State::FilterProgram => "the filter program",
            State::Mark => "the voice's mark",
            State::Ad => "the attack and decay",
            State::Sr => "the sustain and release",
            State::Effect => "the voice's one effect",
            State::WaveProgram => "the waveform program",
            State::PulseProgram => "the pulse program",
            State::Arpeggio => "the voice's arpeggio",
            State::PulseStart => "the voice's pulse restart",
            State::CutoffStart => "the voice's cutoff restart",
            State::HardRestart => "the voice's hard restart",
            State::Reattack => "the voice's re-attack",
        }
    }
}

/// What writes it: a command, by opcode and operands, or a note's velocity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    Cmd(u8, u8, u8),
    Velocity,
}

/// What each set of NST's switches is, a command's being the ones either operand has.
const SWITCHES: [&[State]; 16] = {
    use State::{CutoffStart as C, HardRestart as H, PulseStart as P, Reattack as R};
    [&[], &[P], &[C], &[P, C], &[H], &[P, H], &[C, H], &[P, C, H],
     &[R], &[P, R], &[C, R], &[P, C, R], &[H, R], &[P, H, R], &[C, H, R], &[P, C, H, R]]
};

/// What `w` writes in the player.
pub fn writes(w: Writer) -> &'static [State] {
    use State::*;
    match w {
        Writer::Velocity => &[Sr],
        Writer::Cmd(op, p1, p2) => match op {
            cmds::TEMPO | cmds::SWING => &[Tempo],
            cmds::VOLUME => &[Volume],
            cmds::CUTOFF => &[Cutoff],
            cmds::FILTER if p1 == 0 => &[Routing, FilterProgram],
            cmds::FILTER | cmds::FROUTE => &[Routing],
            cmds::MARK => &[Mark],
            cmds::ADSR => &[Ad, Sr],
            cmds::AD => &[Ad],
            cmds::SR => &[Sr],
            cmds::FX | cmds::VIBSET | cmds::VIBRATO | cmds::BND => &[Effect],
            cmds::RPT => match p1 {
                1 => &[WaveProgram],
                2 => &[PulseProgram],
                3 => &[FilterProgram],
                _ => &[],
            },
            cmds::ARP => &[Arpeggio],
            cmds::NST => SWITCHES[((p1 | p2) & 15) as usize],
            _ => &[],
        },
    }
}

/// Where a writer on a tick comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A clip's command: the voice, the clip (its index on the voice) and the pattern row.
    Clip { voice: usize, clip: usize, seq: u8, row: u32 },
    /// The velocity of the note struck on a clip's pattern row.
    Velocity { voice: usize, clip: usize, seq: u8, row: u32 },
    /// An automation lane's event: the seat (3 the global lane) and its index there.
    Lane { seat: usize, index: usize },
}

impl Source {
    /// The voice it runs on: a clip's or a lane's own, and the global lane's voice 1, where
    /// `pack3::lower` puts its events.
    pub fn voice(self) -> usize {
        match self {
            Source::Clip { voice, .. } | Source::Velocity { voice, .. } => voice,
            Source::Lane { seat, .. } => if seat == 3 { 0 } else { seat },
        }
    }

    /// When it runs on its tick, earliest first: by voice, then the velocity with the note's
    /// init, the global lane's events, the voice's lane's in their order, and the clip's command.
    pub fn runs(self) -> (usize, u8, usize) {
        match self {
            Source::Velocity { voice, .. } => (voice, 0, 0),
            Source::Lane { seat: 3, index } => (0, 1, index),
            Source::Lane { seat, index } => (seat, 2, index),
            Source::Clip { voice, .. } => (voice, 3, 0),
        }
    }
}

/// One writer on a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct On {
    pub source: Source,
    pub writer: Writer,
}

/// The note struck on a pattern step, where it carries a velocity: a gliding note's glide byte is
/// its rate instead.
fn velocity(step: &[u8]) -> bool {
    step.len() >= 4 && step[0] != 0 && step[0] != 0x60 && step[1] & 0x10 == 0 && step[3] >> 4 != 0
}

/// Every writer the song runs on the ticks of `range`, by tick.
pub fn on_ticks(song: &Song, range: Range<u32>) -> BTreeMap<u32, Vec<On>> {
    let mut out: BTreeMap<u32, Vec<On>> = BTreeMap::new();
    for v in 0..3 {
        for g in song.segments(v) {
            let (a, b) = (g.start.max(range.start), (g.start + g.len).min(range.end));
            let seq = song.arrangement[v][g.clip].seq;
            let (pat, cl) = (song.pool.get(seq as usize), song.cmds.get(seq as usize));
            for t in a..b {
                let row = g.offset + (t - g.start);
                let (r, c) = (row as usize, row as usize * 3);
                if let Some(k) = cl.and_then(|cl| cl.get(c..c + 3)).filter(|k| k[0] != 0) {
                    out.entry(t).or_default().push(On { source: Source::Clip { voice: v, clip: g.clip, seq, row }, writer: Writer::Cmd(k[0], k[1], k[2]) });
                }
                if pat.and_then(|p| p.get(r * 4..r * 4 + 4)).is_some_and(velocity) {
                    out.entry(t).or_default().push(On { source: Source::Velocity { voice: v, clip: g.clip, seq, row }, writer: Writer::Velocity });
                }
            }
        }
    }
    for (seat, lane) in song.automation.iter().enumerate() {
        for (index, e) in lane.iter().enumerate() {
            let t = u16::from_le_bytes([e[0], e[1]]) as u32;
            if range.contains(&t) && e[2] != 0 {
                out.entry(t).or_default().push(On { source: Source::Lane { seat, index }, writer: Writer::Cmd(e[2], e[3], e[4]) });
            }
        }
    }
    out
}

/// The state two writers both write, where they compete: every voice's for what is one for the
/// whole song, the same voice's for the rest.
pub fn contested(a: (Writer, usize), b: (Writer, usize)) -> Option<State> {
    let wb = writes(b.0);
    writes(a.0).iter().copied().find(|s| wb.contains(s) && (s.global() || a.1 == b.1))
}

/// The writers among `on` -- a tick's -- that `w`, run on voice `v`, would compete with there, and
/// what each would contest; `except` leaves out the ones it replaces or is.
pub fn rivals<'a: 'b, 'b>(on: &'a [On], v: usize, w: Writer, except: &'b dyn Fn(&Source) -> bool) -> impl Iterator<Item = (&'a On, State)> + 'b {
    on.iter().filter(move |o| !except(&o.source)).filter_map(move |o| Some((o, contested((w, v), (o.writer, o.source.voice()))?)))
}

/// Every place the song plays pattern `seq`'s row `row`: the voice, the clip there and the tick.
pub fn plays_of(song: &Song, seq: u8, row: u32) -> Vec<(usize, usize, u32)> {
    let mut out = Vec::new();
    for v in 0..3 {
        for g in song.segments(v) {
            if song.arrangement[v][g.clip].seq == seq && (g.offset..g.offset + g.len).contains(&row) {
                out.push((v, g.clip, g.start + row - g.offset));
            }
        }
    }
    out
}

