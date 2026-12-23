// Command-lane opcodes, the CMD_* numbering. The values are the save file's -- a song stores each
// command as its raw type byte -- so they move only through `MOVES` below, with
// `song::SAVE_VERSION` raised alongside.
//
// One definition for every consumer: a front-end keeping a table of its own would drift from
// this numbering and author one command as another.

pub const NONE: u8 = 0;
pub const TEMPO: u8 = 1;
pub const VOLUME: u8 = 2;
pub const FILTER: u8 = 3;
/// FILTER's p2 that leaves the pass band as it is: the command sets the filter control ($d417)
/// alone, which is what GoatTracker's `Bxy` does. 0-7 are the pass bands themselves, 0 none open.
pub const FILTER_KEEP: u8 = 8;
pub const MARK: u8 = 4;
pub const SWING: u8 = 5;
pub const ADSR: u8 = 6;
// A global among the per-note commands: `global_lane` tests membership, never a range.
pub const CUTOFF: u8 = 7;
// Per-note, and packable despite naming a cursor: what the player receives is the resolved byte
// offset into VIB_FLAT, not the (program, row) pair the composer authored.
pub const VIBRATO: u8 = 8;
// The two halves of the envelope on their own. GoatTracker's 5XY/6XY write one register each
// and leave the other alone, which CMD_ADSR cannot express.
pub const AD: u8 = 9;
pub const SR: u8 = 10;
// GoatTracker's pitch commands as one SIDbase effect command -- p1 the kind (0 = back to what the
// instrument itself does, 1 = portamento up, 2 = down, 3 = toneporta), p2 a 1-based index into
// the song's speed table (`SaveFile.speeds`). Kind 4, the vibrato, is VIBSET;
// `Song::promote_vib_index` upgrades an older file's kind-4 rows on load.
pub const FX: u8 = 11;
// GoatTracker's 8XY / 9XY / AXY off a note row -- re-point the voice's wave / pulse / filter
// program from any row. p1 = which program (1 wave, 2 pulse, 3 filter), p2 = the pool lane
// holding the program (0 = stop it).
pub const RPT: u8 = 12;
// SidFactory2's per-voice filter mask -- the routing nibble alone, the resonance and the running
// program's own bits kept. p1 = the mask.
pub const FROUTE: u8 = 13;
// The Vibrato, set on a sounding note: p1 = leg 2..127 | follows the note << 7, p2 = depth.
// GoatTracker's 4XY and SidFactory2's T1 import to it; the packer lowers it to the player's
// `c_vibset`.
pub const VIBSET: u8 = 14;
// A pitch-bend breakpoint: p1 whole semitones from the sounding note, signed; p2 the fraction in
// 1/256ths of one.
pub const BND: u8 = 15;
// An arpeggio of the song's own -- an Arp lane program, the chord library's or one an instrument
// plays: p1 the pool lane holding it, 0 the empty ARP (each instrument's own arpeggio again). The
// sounding note's, the next note starting from its instrument; under Sticky ARP
// (`params.arp_sticky`) the voice's until the next ARP.
pub const ARP: u8 = 16;
// What a voice's notes do as they start, from this step until its next NST: four switches, a bit each of
// both operands. p1 the switches the command sets, p2 the ones it turns on, so a bit in p1 alone is a
// switch off; one in p2 alone gives the switch back to each instrument, and one in neither is left as it
// is. On the step of a note it is that note's already.
pub const NST: u8 = 17;
/// NST's switches: the pulse curve starts over, the filter program does, the hard restart, the re-attack.
pub const NST_PULSE: u8 = 1;
pub const NST_CUTOFF: u8 = 2;
pub const NST_HR: u8 = 4;
pub const NST_REATTACK: u8 = 8;

/// What an NST does with one of its switches, where it does not leave it as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    /// each instrument's own again
    Own,
}

pub fn nst_switch((p1, p2): (u8, u8), switch: u8) -> Option<Switch> {
    match (p1 & switch != 0, p2 & switch != 0) {
        (false, false) => None,
        (true, true) => Some(Switch::On),
        (true, false) => Some(Switch::Off),
        (false, true) => Some(Switch::Own),
    }
}

/// The operands `nst_switch` reads as `to`, the other switches as they were.
pub fn nst_with((p1, p2): (u8, u8), switch: u8, to: Option<Switch>) -> (u8, u8) {
    let bit = |p: u8, on: bool| if on { p | switch } else { p & !switch };
    (bit(p1, matches!(to, Some(Switch::On | Switch::Off))), bit(p2, matches!(to, Some(Switch::On | Switch::Own))))
}

// 3-letter mnemonics for the editors, indexed by opcode. "CTO" not "CUT", which reads as a note
// cut. FLT is the filter value (resonance + routing); FLV, the voice the filter follows, is the
// song's setting and the track headers' tag, not a command. VIB is the Vibrato and VBC the
// Vibrato curve.
pub const NAMES: [&str; 18] =
    ["---", "TMP", "VOL", "FLT", "MRK", "SWG", "ADS", "CTO", "VBC", "AD.", "SR.", "FX.", "RPT", "FRT",
     "VIB", "BND", "ARP", "NST"];

pub fn name(ctype: u8) -> &'static str {
    NAMES.get(ctype as usize).copied().unwrap_or("???")
}

// Every opcode a save-file version moved or dropped: `MOVES[v - 1]` takes a version-v file's
// opcodes to version v+1's, `None` for a command that left, and an opcode a step does not list
// keeps its number. `Song::from_save` walks an older file through every step, so a command moves
// or leaves here and only here -- one step per `song::SAVE_VERSION`, raised with it. Every
// command in the set plays: one the player cannot play is not offered at all.
pub const MOVES: &[&[(u8, Option<u8>)]] = &[
    // 1 -> 2: the five that never played left -- FILTER_VOICE 4, NOTE_DELAY 7, NOTE_CUT 8,
    // RETRIGGER 9 and EFFECT_POS 11 -- and the fifteen that do closed up
    &[(4, None), (5, Some(4)), (6, Some(5)), (7, None), (8, None), (9, None), (10, Some(6)),
      (11, None), (12, Some(7)), (13, Some(8)), (14, Some(9)), (15, Some(10)), (16, Some(11)),
      (17, Some(12)), (18, Some(13)), (19, Some(14)), (20, Some(15))],
    // 2 -> 3: no command moved; the vibrato generator's knobs did (`song::SAVE_VERSION`)
    &[],
    // 3 -> 4: no command moved; a SIDbase song's Arpeggio lane default did
    &[],
];

// `op` as a version-`from` file stores it, in this build's numbering; `None` for a command that
// left. Version 1 is the first, so a file claiming less reads as one.
pub fn upgrade(op: u8, from: u32) -> Option<u8> {
    MOVES.iter().skip(from.max(1) as usize - 1).try_fold(op, |op, step| {
        match step.iter().find(|&&(old, _)| old == op) {
            Some(&(_, to)) => to,
            None => Some(op),
        }
    })
}

// May this opcode ride the song-anchored global lane (automation seat 3)? Tempo, volume, filter
// routing and cutoff go there -- what is not one instrument's business -- and ADSR, vibrato and
// MARK stay on the per-voice seats. Membership rather than a compare: CUTOFF is a global
// numbered among the per-note commands.
//
// Enforced in the packer rather than left to the player: a per-voice opcode on seat 3 stores
// through X = 3, which reaches a real byte (every such array is 4 wide) and is then read by
// nobody -- silently doing nothing, which is the worst of the three possible behaviours.
pub fn global_lane(ctype: u8) -> bool {
    matches!(ctype, TEMPO | VOLUME | FILTER | SWING | CUTOFF)
}

// May this opcode ride a per-voice seat (0-2)? The mirror of global_lane, and the same
// enforcement point. TEMPO, VOLUME and SWING are voice-independent state and are not on it, so
// they have one route in; that is what makes "which seat does this go on" answerable from the
// parameter alone.
//
// CUTOFF is on both lists, and the two are not equivalent: from any seat it writes
// filt_val[filter_v], but only seat 3 sets H_HR_FLAGS bit 2, so a voice-seat cutoff does not set
// up the instrument's filter release. The editor warns about this where it is authored.
pub fn voice_lane(ctype: u8) -> bool {
    matches!(ctype, MARK | ADSR | AD | SR | CUTOFF | FX | RPT | VIBSET | ARP | NST)
}

// What the seat's "add a sub-lane" picker offers, and what the packer accepts. One function so
// the timeline and the seat list cannot drift -- the same reason this module exists at all.
// VIBRATO is refused on every seat for its own reason (its row index means different things in
// the two walks and nothing translates it on this path).
pub fn seat_opcodes(seat: usize) -> Vec<u8> {
    (1..NAMES.len() as u8)
        .filter(|&c| c != VIBRATO)
        .filter(|&c| if seat == 3 { global_lane(c) } else { voice_lane(c) })
        .collect()
}

// ---- how a sub-lane draws an opcode -------------------------------------------------------
// An automation sub-lane is a view of one opcode's events on one seat, so it has to know what
// its operands mean before it can draw them. Here rather than in the front-end for the reason
// above, and because the piano roll's bottom lanes ask the same question of the same opcodes.

pub enum Shape {
    /// p1 is a value on one continuous axis, so the lane reads as a held step curve with a
    /// draggable breakpoint per event: a continuous parameter reads as a breakpoint envelope.
    Scalar { min: u8, max: u8 },
    /// p1 names one of a small set, or is an id. A labelled marker; a height would be noise.
    Select,
    /// p1/p2 are not one axis -- a packed word, two registers, two nibbles, a curve coordinate.
    /// A labelled marker plus its own small editor. Drawing a swing word on a vertical axis
    /// would be a lie about what the number is.
    Composite,
}

pub fn shape(ctype: u8) -> Shape {
    match ctype {
        TEMPO => Shape::Scalar { min: 1, max: 15 },    // see param_range: an editor clamp
        VOLUME => Shape::Scalar { min: 0, max: 15 },   // $d418 lo nibble
        CUTOFF => Shape::Scalar { min: 0, max: 255 },
        MARK | ARP => Shape::Select,
        _ => Shape::Composite,
    }
}

// The operand labels, in p1/p2 order. Length is how many operands the opcode reads, so an
// editor draws one field or two from this alone.
pub fn params(ctype: u8) -> &'static [&'static str] {
    match ctype {
        TEMPO => &["frames/tick"],
        VOLUME => &["volume"],
        FILTER => &["res+routing", "mode"],
        MARK => &["event id"],
        SWING => &["word lo", "word hi"],
        ADSR => &["AD", "SR"],
        FX => &["kind", "speed"],
        RPT => &["program", "lane"],
        CUTOFF => &["cutoff"],
        VIBRATO => &["curve", "row"],
        VIBSET => &["rate", "depth"],
        BND => &["semitones", "fine"],
        ARP => &["arpeggio"],
        NST => &["switches", "on"],
        FROUTE => &["routing mask"],
        AD => &["AD"],
        SR => &["SR"],
        _ => &[],
    }
}

// What each operand may be set to, in p1/p2 order -- the range an editor clamps its field to.
// Here rather than in a front-end for the reason this module exists at all: the timeline's
// breakpoint editor and the raw event table both offer these fields, and an unbounded DragValue
// on a 4-bit register is an invitation to author a value the player masks away.
//
// A range is what the opcode reads, not what a register holds: CMD_VOLUME masks to $0f before
// storing, so 0-15 is the whole of it. TEMPO is the exception, explained in its own match arm:
// its range is narrower than the byte, deliberately. Operands that are two packed fields (ADSR's
// nibble pairs, SWING's word halves, FILTER's res+routing byte) span the full byte here and get
// a field per field in the editor -- the byte is not the thing being authored.
pub fn param_range(ctype: u8, which: usize) -> (u8, u8) {
    match (ctype, which) {
        // CMD_TEMPO's p1 is `song_speed` entire -- a full byte, and the player will play any of
        // it. This 1-15 is an editor clamp, not the format's: nobody writes a tune slower than
        // 15 frames a tick, and spending 240 unreachable values on the axis makes the lane
        // unreadable (255 steps in a 46px row). Widen it here (and in `shape`, which has to
        // agree) if a song ever wants slower -- it is one number, and the on-disk byte is the
        // same.
        (TEMPO, 0) => (1, 15),
        (VOLUME, 0) => (0, 15),          // $d418 lo nibble
        (FILTER, 1) => (0, FILTER_KEEP), // pass band: off/LP/BP/HP and their combinations, or keep
        // The operands whose accepted set is a fact about the opcode, so a field can state it:
        // `pack3::cmd_row` refuses everything else, and a range that offers it is an invitation
        // to author a song that then will not export.
        (FX, 0) => (0, 3),        // 0 back to the instrument's own, 1 up, 2 down, 3 toneporta
        (RPT, 0) => (1, 3),       // which program: 1 wave, 2 pulse, 3 filter (0 is refused)
        (FROUTE, 0) => (0, 15),   // the routing nibble alone; `cmd_row` masks off the rest
        (NST, 0 | 1) => (0, 15),  // four switches
        // Everything else is the whole byte. The rest of the narrow ones cannot be stated here:
        // CMD_FX's speed index, CMD_RPT's lane and CMD_VIBRATO's curve/row name rows of the
        // song's own tables, and CMD_VIBSET's p1 is a leg packed beside a flag -- the song
        // narrows those (`Song::operand_range`).
        _ => (0, 255),
    }
}

// Whether an operand is nibbles the chip takes as they stand -- an envelope's two pairs, the filter's
// resonance beside its routing bits, the volume, a filter route's mask -- and so is shown in hex,
// one digit a nibble, as the SID's registers are written. And NST's, four switches to a digit.
pub fn hex_operand(ctype: u8, which: usize) -> bool {
    matches!((ctype, which), (ADSR | NST, 0 | 1) | (AD | SR | FILTER | VOLUME | FROUTE, 0))
}

// The sub-lane's own name. Longer than the 3-letter mnemonic because a lane header has the room
// and "Cutoff" is what a composer is looking for, not "CTO".
pub fn label(ctype: u8) -> &'static str {
    match ctype {
        NONE => "(none)",
        TEMPO => "Tempo",
        VOLUME => "Volume",
        FILTER => "Filter",
        MARK => "Mark",
        SWING => "Swing",
        ADSR => "ADSR",
        CUTOFF => "Cutoff",
        VIBRATO => "Vibrato curve",
        VIBSET => "Vibrato",
        BND => "Pitch bend",
        ARP => "Arpeggio",
        NST => "Note start",
        FX => "Effect",
        RPT => "Re-point",
        FROUTE => "Filter route",
        AD => "Attack/Decay",
        SR => "Sustain/Release",
        _ => "???",
    }
}

