//! pack3: a `Song` lowered into the player's blob.
//!
//! What it produces (`Packed`): the sections of one blob, written in two forms by `write_dir` --
//! the text form (`song_data.inc`, labels assembled by c2 at `BLOB_ADDR`) and the binary form
//! (`blob.bin`, the same sections, with no header: the player takes the song's constants as
//! immediates). `song_defs.inc` carries the axes the build passes to c2 and the song's value
//! defines, which the player reads by name. Handler addresses in the blob's `cmd_lo/hi` are the
//! assembly's: the text form resolves them by symbol, the binary form carries the opcode as a
//! placeholder until `blob` is handed the addresses.

pub mod bend;
pub mod curve;
pub mod hostidx;
pub mod nst;
pub mod place;
pub mod image;
pub mod export;
pub mod fuse;
pub mod vib17;
pub mod wave;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use crate::song::{Lane, Song};
use curve::{encode_curve, place_filt, place_vib, rows_of, LoopKind, Placed, Pool, Row};

/// The packer's own command ops, which the rows carry and `handler` names: not the save file's
/// numbers (`crate::cmds`), which `cmd_row` translates and which move without touching these.
pub const CMD_NAMES: [&str; 34] =
    ["NONE", "TEMPO", "VOLUME", "FILTER", "FLV", "MARK", "SWING", "NDL", "NCT", "RTG", "ADSR", "FXP", "CUTOFF", "VIB", "AD", "SR", "FX", "RPT", "RPP", "RPF", "FXRESET", "FROUTE", "VSKIP", "VIBSET", "BEND", "BENDPU", "BENDPD", "BENDL", "ARP", "ARPM", "ARPCLR", "ARPCLRM", "CUTSTART", "ARPLIVE"];

/// The handler each opcode dispatches to, by name -- the symbols `player3.s` exports.
pub fn handler(op: u8) -> Option<&'static str> {
    Some(match op {
        1 => "c_tempo",
        2 => "c_vol",
        3 => "c_filter",
        5 => "c_mark",
        6 => "c_swing",
        10 => "c_adsr",
        12 => "c_cutoff",
        13 => "c_vib",
        14 => "c_ad",
        15 => "c_sr",
        16 => "c_fx",        // CMD_FX kinds 1-4
        17 => "c_fxp",       // CMD_RPT kind 1 (wave) -- internal opcodes 17-20, never on disk
        18 => "c_rpp",       // CMD_RPT kind 2 (pulse)
        19 => "c_rpf",       // CMD_RPT kind 3 (filter)
        20 => "c_fxreset",   // CMD_FX kind 0
        21 => "c_frout",     // CMD_FROUTE, SF2's per-voice filter mask
        22 => "c_vskip",     // CMD_FX kind 8 under GOC_VSKIP -- internal, never on disk
        23 => "c_vibset",    // the Vibrato's set command: CMD_VIBSET's
                             //   (rate | follows << 7, depth)
        24 => "c_bend",      // a pitch-bend line (CMD_BND): p1 its rate, p2 its end, speed entries
        25 => "c_bendpu",    // the same line straight in pitch (Bend lines: Pitch), up / down: p1 its record
        26 => "c_bendpd",    //   (step, K, end; the bnp_ columns), p2 its calls
        27 => "c_bendl",     // the same line riding on top (Layered pitch): p1 its record (rate, end
                             //   offset, calls; the bnl_ columns)
        28 => "c_arp",       // CMD_ARP on a note's row: p1 the program's first row in atab, p2 its
        29 => "c_arpm",      //   frames-1 a row; off a note, p1 the row before it
        30 => "c_arpclr",    // the empty ARP under Sticky ARP, on a note's row / off one: p1/p2
        31 => "c_arpclrm",   //   the sounding record's own program, as c_arp / c_arpm take them
        32 => "c_cutstart",  // CUTOFF on the tick of a note that restarts the cutoff program, under
                             //   CUT_START: p1 the note's Start, its program's jumps moved with it
        33 => "c_arp1",      // a live arpeggio's row (`Opts::live_arp`): c_arp's seeding without its
                             //   Sticky selection, which belongs to the song -- internal, never on disk
        _ => return None,
    })
}

/// GoatTracker's 96-note PAL table (C-0 = index 0), the table the player ships: the static table
/// of `gplay.c`, the one `gt2reloc` embeds in every GoatTracker `.sid`, not the editor's computed
/// one at 440 Hz (64 of 95 notes apart by 1..16 units). Packed GT songs use this version, so it
/// is the one most people have actually heard. Byte-exact with GT's exports on a plain note.
const GT_FREQ_LO: [u8; 96] = [
    0x17, 0x27, 0x39, 0x4b, 0x5f, 0x74, 0x8a, 0xa1, 0xba, 0xd4, 0xf0, 0x0e, 0x2d, 0x4e, 0x71, 0x96,
    0xbe, 0xe8, 0x14, 0x43, 0x74, 0xa9, 0xe1, 0x1c, 0x5a, 0x9c, 0xe2, 0x2d, 0x7c, 0xcf, 0x28, 0x85,
    0xe8, 0x52, 0xc1, 0x37, 0xb4, 0x39, 0xc5, 0x5a, 0xf7, 0x9e, 0x4f, 0x0a, 0xd1, 0xa3, 0x82, 0x6e,
    0x68, 0x71, 0x8a, 0xb3, 0xee, 0x3c, 0x9e, 0x15, 0xa2, 0x46, 0x04, 0xdc, 0xd0, 0xe2, 0x14, 0x67,
    0xdd, 0x79, 0x3c, 0x29, 0x44, 0x8d, 0x08, 0xb8, 0xa1, 0xc5, 0x28, 0xcd, 0xba, 0xf1, 0x78, 0x53,
    0x87, 0x1a, 0x10, 0x71, 0x42, 0x89, 0x4f, 0x9b, 0x74, 0xe2, 0xf0, 0xa6, 0x0e, 0x33, 0x20, 0xff,
];
const GT_FREQ_HI: [u8; 96] = [
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x02, 0x02, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x03, 0x04, 0x04, 0x04, 0x04, 0x05, 0x05, 0x05, 0x06, 0x06,
    0x06, 0x07, 0x07, 0x08, 0x08, 0x09, 0x09, 0x0a, 0x0a, 0x0b, 0x0c, 0x0d, 0x0d, 0x0e, 0x0f, 0x10,
    0x11, 0x12, 0x13, 0x14, 0x15, 0x17, 0x18, 0x1a, 0x1b, 0x1d, 0x1f, 0x20, 0x22, 0x24, 0x27, 0x29,
    0x2b, 0x2e, 0x31, 0x34, 0x37, 0x3a, 0x3e, 0x41, 0x45, 0x49, 0x4e, 0x52, 0x57, 0x5c, 0x62, 0x68,
    0x6e, 0x75, 0x7c, 0x83, 0x8b, 0x93, 0x9c, 0xa5, 0xaf, 0xb9, 0xc4, 0xd0, 0xdd, 0xea, 0xf8, 0xff,
];
/// GoatTracker's computed 440 Hz table, as a song exported with it embeds, `params.freq_table` 2.
const GT440_FREQ_LO: [u8; 96] = [
    0x16, 0x27, 0x39, 0x4b, 0x5f, 0x74, 0x8a, 0xa1, 0xba, 0xd4, 0xf0, 0x0e, 0x2d, 0x4e, 0x71, 0x96,
    0xbe, 0xe7, 0x14, 0x42, 0x74, 0xa9, 0xe0, 0x1b, 0x5a, 0x9c, 0xe2, 0x2d, 0x7b, 0xcf, 0x27, 0x85,
    0xe8, 0x51, 0xc1, 0x37, 0xb4, 0x38, 0xc4, 0x59, 0xf7, 0x9d, 0x4e, 0x0a, 0xd0, 0xa2, 0x81, 0x6d,
    0x67, 0x70, 0x89, 0xb2, 0xed, 0x3b, 0x9c, 0x13, 0xa0, 0x45, 0x02, 0xda, 0xce, 0xe0, 0x11, 0x64,
    0xda, 0x76, 0x39, 0x26, 0x40, 0x89, 0x04, 0xb4, 0x9c, 0xc0, 0x23, 0xc8, 0xb4, 0xeb, 0x72, 0x4c,
    0x80, 0x12, 0x08, 0x68, 0x39, 0x80, 0x45, 0x90, 0x68, 0xd6, 0xe3, 0x99, 0x00, 0x24, 0x10, 0xff,
];
const GT440_FREQ_HI: [u8; 96] = [
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x02, 0x02, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x03, 0x04, 0x04, 0x04, 0x04, 0x05, 0x05, 0x05, 0x06, 0x06,
    0x06, 0x07, 0x07, 0x08, 0x08, 0x09, 0x09, 0x0a, 0x0a, 0x0b, 0x0c, 0x0d, 0x0d, 0x0e, 0x0f, 0x10,
    0x11, 0x12, 0x13, 0x14, 0x15, 0x17, 0x18, 0x1a, 0x1b, 0x1d, 0x1f, 0x20, 0x22, 0x24, 0x27, 0x29,
    0x2b, 0x2e, 0x31, 0x34, 0x37, 0x3a, 0x3e, 0x41, 0x45, 0x49, 0x4e, 0x52, 0x57, 0x5c, 0x62, 0x68,
    0x6e, 0x75, 0x7c, 0x83, 0x8b, 0x93, 0x9c, 0xa5, 0xaf, 0xb9, 0xc4, 0xd0, 0xdd, 0xea, 0xf8, 0xff,
];

/// SidFactory2 driver 11's frequency table, the one SF2 imports select: the 96 words at `$16f0` /
/// `$1690` of `sf2driver11_05.prg`, identical in every driver-11 version (11.00 to 11.05, at their
/// own addresses); 62 of 96 notes a unit or more off GoatTracker's static table, B-7 `$fd2e`
/// where GT clamps to `$ffff`. `params.freq_table` 1 selects it; its top is `new_freq_table`'s.
const SF2_FREQ_LO: [u8; 96] = [
    0x16, 0x27, 0x38, 0x4b, 0x5f, 0x73, 0x8a, 0xa1, 0xba, 0xd4, 0xf0, 0x0e, 0x2d, 0x4e, 0x71, 0x96,
    0xbd, 0xe7, 0x13, 0x42, 0x74, 0xa9, 0xe0, 0x1b, 0x5a, 0x9b, 0xe2, 0x2c, 0x7b, 0xce, 0x27, 0x85,
    0xe8, 0x51, 0xc1, 0x37, 0xb4, 0x37, 0xc4, 0x57, 0xf5, 0x9c, 0x4e, 0x09, 0xd0, 0xa3, 0x82, 0x6e,
    0x68, 0x6e, 0x88, 0xaf, 0xeb, 0x39, 0x9c, 0x13, 0xa1, 0x46, 0x04, 0xdc, 0xd0, 0xdc, 0x10, 0x5e,
    0xd6, 0x72, 0x38, 0x26, 0x42, 0x8c, 0x08, 0xb8, 0xa0, 0xb8, 0x20, 0xbc, 0xac, 0xe4, 0x70, 0x4c,
    0x84, 0x18, 0x10, 0x70, 0x40, 0x70, 0x40, 0x78, 0x58, 0xc8, 0xe0, 0x98, 0x08, 0x30, 0x20, 0x2e,
];
const SF2_FREQ_HI: [u8; 96] = [
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x02, 0x02, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x03, 0x04, 0x04, 0x04, 0x04, 0x05, 0x05, 0x05, 0x06, 0x06,
    0x06, 0x07, 0x07, 0x08, 0x08, 0x09, 0x09, 0x0a, 0x0a, 0x0b, 0x0c, 0x0d, 0x0d, 0x0e, 0x0f, 0x10,
    0x11, 0x12, 0x13, 0x14, 0x15, 0x17, 0x18, 0x1a, 0x1b, 0x1d, 0x1f, 0x20, 0x22, 0x24, 0x27, 0x29,
    0x2b, 0x2e, 0x31, 0x34, 0x37, 0x3a, 0x3e, 0x41, 0x45, 0x49, 0x4e, 0x52, 0x57, 0x5c, 0x62, 0x68,
    0x6e, 0x75, 0x7c, 0x83, 0x8b, 0x93, 0x9c, 0xa5, 0xaf, 0xb9, 0xc4, 0xd0, 0xdd, 0xea, 0xf8, 0xfd,
];

/// SidFactory2's table is 96 words and its wave walker indexes it with `col1 & $7f`, so an
/// absolute wave-table note of 96..127 reads past it, into the driver's own bytes -- and that is
/// not an accident of one song: a very high absolute note is how SF2 writes a noise hit. These
/// are those 31 words, driver indices 96..126 read out of `sf2driver11_05.prg` at `$16f0 + i`
/// (low) and `$1690 + i` (high) -- the high bytes are the low table's own first 31, which is what
/// reading one table's length past another gets you. Our index is SF2's + 1, so they fill
/// 97..127 and SF2's unreachable index 127 is a clamp.
/// This is bug-for-bug fidelity to a driver reading off the end of its table, and it applies to
/// the SF2 table only -- `freq_table` 0 keeps the clamp, so every other origin keeps its one top.
/// Clamped instead, these noise onsets sound lower in pitch than the source.
const SF2_FREQ_OVER_LO: [u8; 31] = [
    0xb4, 0x00, 0xc5, 0xd6, 0x2d, 0x2d, 0x2d, 0x2d, 0x21, 0x30, 0x4e, 0x45, 0x64, 0x72, 0xf2, 0x2d,
    0x00, 0x09, 0x1f, 0x03, 0x06, 0x00, 0x07, 0x0e, 0x01, 0x02, 0x04, 0xfe, 0xfd, 0xfb, 0x00,
];
const SF2_FREQ_OVER_HI: [u8; 31] = [
    0x16, 0x27, 0x38, 0x4b, 0x5f, 0x73, 0x8a, 0xa1, 0xba, 0xd4, 0xf0, 0x0e, 0x2d, 0x4e, 0x71, 0x96,
    0xbd, 0xe7, 0x13, 0x42, 0x74, 0xa9, 0xe0, 0x1b, 0x5a, 0x9b, 0xe2, 0x2c, 0x7b, 0xce, 0x27,
];

/// The table `which` names, as its source ships it, and the fixed-row ceiling that travels with
/// it: `params.freq_table` 0 = GoatTracker's static table (the default), 1 = SidFactory2's. A song
/// ships it moved by its Tuning, `freq_table_for`. The 128-entry shape is one; the
/// top differs, and deliberately -- GT's clamps, SF2's carries what its driver actually reads
/// there (above), which keeps SF2 imports true to the source.
///
/// GoatTracker's table in SIDbase numbering (index n = GT note n-1; index 0 repeats C-0; 1..96 =
/// GT's C-0..B-7; 97..127 clamped to B-7), shipped as GT exports it: GT's B-7 is $ffff in the
/// static table, not the halving scheme's $f820, which is A#-7's word, so a table padded from A#-7
/// puts every B-7 a GT song plays 54 cents flat. CensorEd and SIDbase songs clamp at the same top:
/// GT's own player reads past its table there and CensorEd 1.7 wrapped, so there is no source
/// behaviour to keep.
///
/// The top is returned rather than restated at the point of use: a test of `freq_table` far from
/// `tuned_freq_table`'s `match` would let a third table added there keep GT's ceiling without
/// anything catching it. One `match` decides both.
pub fn new_freq_table(which: u8) -> (Vec<u8>, Vec<u8>, u32) {
    tuned_freq_table(which, 0)
}

/// The table a song ships: its Frequency table, every note moved by its Tuning. Whatever reads the
/// song's notes as frequencies reads this one, or a tuned song's glides never land where it plays them.
pub fn freq_table_for(p: &crate::song::Params) -> (Vec<u8>, Vec<u8>, u32) {
    tuned_freq_table(p.freq_table, p.tuning)
}

/// `which`'s table with every word times 2^(cents/1200), rounded, inside the register's
/// $0001-$ffff. GoatTracker's B-7 is its clamp, $ffff, rather than the note, so it moves from twice
/// B-6: moved as it stands, it would go flat by the tuning down. 0 cents is the table byte for byte.
fn tuned_freq_table(which: u8, cents: i16) -> (Vec<u8>, Vec<u8>, u32) {
    let k = 2f64.powf(f64::from(cents) / 1200.0);
    let words = |lo: &[u8], hi: &[u8]| -> Vec<u16> {
        let w: Vec<u16> = lo.iter().zip(hi).map(|(&l, &h)| u16::from_le_bytes([l, h])).collect();
        if cents == 0 {
            return w;
        }
        (0..w.len()).map(|i| {
            let f = if w[i] == 0xffff && i >= 12 { 2.0 * f64::from(w[i - 12]) } else { f64::from(w[i]) };
            (f * k).round().clamp(1.0, 65535.0) as u16
        }).collect()
    };
    // index 0 repeats C-0, 1..=96 are the table's notes, and 97..127 follow
    let (notes, past, top) = match which {
        // SidFactory2's: no top. Its driver indexes 96..127 straight off the end of its own 96
        // words, which is how SF2 writes a noise hit, so every index it defines is a real note.
        // 125 rather than 127 because the packed wave row's absolute field is 1..=$7d; SF2's 126
        // and 127 have no form and still clamp.
        1 => (words(&SF2_FREQ_LO, &SF2_FREQ_HI), Some(words(&SF2_FREQ_OVER_LO, &SF2_FREQ_OVER_HI)), 125),
        2 => (words(&GT440_FREQ_LO, &GT440_FREQ_HI), None, 96),
        // GoatTracker's: 97..127 are the clamp repeat, so B-7 is the top, the same top for every
        // origin but SidFactory2's.
        _ => (words(&GT_FREQ_LO, &GT_FREQ_HI), None, 96),
    };
    let mut v = vec![notes[0]];
    v.extend_from_slice(&notes);
    match past {
        Some(p) => v.extend_from_slice(&p),
        None => v.resize(128, notes[95]),
    }
    assert_eq!(v.len(), 128);
    (v.iter().map(|w| w.to_le_bytes()[0]).collect(), v.iter().map(|w| w.to_le_bytes()[1]).collect(), top)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    Gt,
    Censored,
    Sf2,
    Sw,
}

impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::Gt => "gt",
            Family::Censored => "censored",
            Family::Sf2 => "sf2",
            Family::Sw => "sw",
        }
    }

    /// A note's pulse program that sets no width goes on from the one the voice had, as GoatTracker's and
    /// SID-Wizard's do. Under the other rules it opens on the instrument's own.
    pub fn width_runs_on(self) -> bool {
        matches!(self, Family::Gt | Family::Sw)
    }
}

/// What a note's hard-restart window does to its voice (`Params::hr_window`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HrWindow {
    /// control $08 and every program stopped
    Stopped,
    /// the gate off, the programs running
    Running,
    /// the gate off, the programs running but the pulse's, which waits for the note
    PulseHeld,
}

/// The window `Params::hr_window` gives a song of `family`'s rules: 0 stopped, 1 running as the origin's own
/// player runs it -- SidFactory2's and SID-Wizard's hold the pulse -- and 2 the pulse held, 3 the pulse
/// running, under any origin. One resolver, read by the packer and the editor.
pub fn hr_window_of(code: u8, family: Family) -> HrWindow {
    match code {
        0 => HrWindow::Stopped,
        1 if matches!(family, Family::Sf2 | Family::Sw) => HrWindow::PulseHeld,
        2 => HrWindow::PulseHeld,
        _ => HrWindow::Running,
    }
}

/// `Params::hr_window` for window `w` under `family`'s rules: the origin's own, 1, where that is it.
pub fn hr_window_code(w: HrWindow, family: Family) -> u8 {
    (0..=3).find(|&c| hr_window_of(c, family) == w).unwrap_or(0)
}

/// Whether an instrument's Gate lead is its own notes' -- how far ahead of each the gate goes off, 1 frame or
/// the voice's 2 -- as in SID-Wizard's players. Under the other rules it is how far ahead of whichever note
/// comes after the instrument's.
pub fn lead_is_the_coming_notes(family: Family) -> bool {
    family == Family::Sw
}

/// The frames ahead of a note of instrument `coming` that the gate goes off, over one of `sounding`, as their
/// leads say; the packer keeps it inside the tick.
pub fn gate_lead(song: &Song, sounding: usize, coming: usize) -> u32 {
    let of = |i: usize| song.instr_gt.get(i).map_or(0, |&g| g as u32 & 0x3f);
    if lead_is_the_coming_notes(family_of_origin(song.params.origin)) {
        if of(coming) == 1 { 1 } else { 2 }
    } else {
        match of(sounding) { 0 => 2, a => a }
    }
}

/// Whether a song's pulse programs wait out their notes' windows, which low rastertime takes away.
pub fn pulse_held(p: &crate::song::Params) -> bool {
    p.low_raster == 0 && hr_window_of(p.hr_window, family_of_origin(p.origin)) == HrWindow::PulseHeld
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Adsr {
    Cadaver,
    Sf2,
    /// GoatTracker's alternative SID write order (`GATE_FIRST`): the gate, then AD and SR
    GateFirst,
    /// the song's `params.write_order` when it names one, else the origin's default: gate first on
    /// GT songs whose HR ADSR is $f000 or more (GoatTracker's altplayer), SF2's order on a
    /// SidFactory2 song and on the other GT songs, Cadaver's elsewhere
    Auto,
    /// the song's own `params.adsr_sf2`: the importer's selection binds
    Song,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Compat {
    Auto,
    On,
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FiltLast {
    /// the song's own `params.filt_last` binds (0 = the origin's default)
    Auto,
    On,
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CutoffSeed {
    Auto,
    Head,
    Fold,
    /// SF2's frame: nothing published on the seize frame, the program's row 0 one frame after
    Hold,
    /// GoatTracker's form: no head at all, the program's row 0 on the seize frame from the cutoff
    /// the SID holds (a Set is absolute, a Ramp adds)
    None,
}

#[derive(Clone, Debug)]
pub struct Opts {
    /// `--vibpark stop` (the rule) or `loop`: a spent curve parks as a stop or loops.
    pub vibpark_stop: bool,
    pub adsr: Adsr,
    pub compat: Compat,
    pub pw_seed: bool,
    pub glide_fused: bool,
    /// `--glide auto`: the song's `params.glide_law` decides (2 = fused), chain when unset
    pub glide_auto: bool,
    /// Low rastertime (`params.low_raster`). Some rules buy fidelity to the source player with
    /// cycles; this unbinds the ones that are a choice, all at once -- `PULSE_SKIP_TICK`,
    /// `FX_ON_FETCH`, `GATE_TICK`, `GATE_ON_TICK`, `NOTE_LATE`, `PULSE_ON_FETCH`, `HR_PULSE_HOLD`,
    /// `NOHR_PULSE_HOLD`, `RT_SKIP 0`, `FILT_ROW_ROUTING`. It does not touch the code paths bound
    /// by what the song's own data needs (`CALCSPEED`, `INS_ROUTE`, `CMD_ESC`, `FW_KEEP`): those
    /// are not a price paid for fidelity, they are what the song says, and switching one off
    /// changes the music.
    pub low_raster: bool,
    /// Buffered writes (`params.buffered_writes`): the composer's, and a cost they chose, so low
    /// rastertime does not unbind it
    pub buffered: bool,
    /// ...and its form (`params.buffer_form`): the Per voice block (`BUF_VOICE`) rather than Full
    pub buffer_voice: bool,
    pub gstagger: bool,
    pub fold: bool,
    /// The step the CMD_CUTOFF rows are rounded to when the song's command rows overflow the
    /// 64-row table after the fold (1 = exact); the retry ladder raises it. Rounding before the
    /// fold would throw away cutoff rows for a table that had room.
    pub cut_step: u32,
    /// Command rows 65-255 ride the stream as a `$bf nn` escape (`CMD_ESC`; the INSTR_ESC shape)
    /// -- the cap is 255 rows instead of the stream byte's 64. The retry ladder sets it after the
    /// fold; a song under 64 rows is byte-identical with or without it (no prefix is escaped).
    pub cmd_esc: bool,
    pub clipstagger: bool,
    pub cutoff_seed: CutoffSeed,
    /// A command line's override of `params.filt_last`, which `Auto` reads
    pub filt_last: FiltLast,
    pub family: Family,
    pub blob_addr: u16,
    /// `--zp`: where player3's zero-page pointer (`ZP`, `ZP+1`) lives. `None` binds nothing, so the
    /// flat's own `.equ ZP $fc` stands; like `blob_addr` it is placement, not packing.
    pub zp: Option<u8>,
    /// The compact layout's four levers, placement like the two above: none of them changes a
    /// register the song writes. `export::link` sets them, from an export's `Layout` or from the
    /// `GOC_*` environment switches, and nothing below reads the environment.
    ///
    /// `pad_trim` (`PAD_TRIM`): no `align 256` before the command handlers or the effect entries.
    /// The page rules they stood in for stay asserted, so a layout that breaks one refuses.
    pub pad_trim: bool,
    /// (`CMD_PAD`) bytes placed before the command handlers instead: what moves the effect
    /// entries back inside one page where trimming the alignment split them.
    pub cmd_pad: u16,
    /// (`GOC_COMPACT`) the blob's tables start at its base, not at the next page boundary.
    /// `blob_addr` is then wherever the caller put it -- straight after the code, for an export.
    pub compact: bool,
    /// (`GOC_STATE`) where the state region sits; `None` is the player's own rule, the page
    /// below the code. It emits no bytes, so this moves the export's claim and nothing else.
    pub state_addr: Option<u16>,
    /// `--freq gen`: the blob's `freq_lo/hi` sections ship zeros and the player's `freq_gen`
    /// generates them on the first call, then goes on to `init` (FREQ_GEN); `ship` (the default)
    /// ships GT's table. Both put every section where the other does.
    pub freq_gen: bool,
    /// Under `freq_gen`, where the generator sits; `None` is straight after the blob. Like
    /// `state_addr` it moves nothing the player reads.
    pub gen_addr: Option<u16>,
    /// `--vib-pages 1|2`: under `--glide fused` a fused curve that does not fit the vibrato pool
    /// may go to a second page (`vtab+256`, the `$b6 nn` prefix, fx 7) before it spills to the
    /// chain; 1 keeps the pool to one page.
    pub vib_pages: u8,
    /// `--filt-pages 1|2`: a cutoff program that does not fit the cutoff pool may go to a second
    /// page (`ftab+256`, the `ins_fpg` column, the seize patches the walker's reads); 1 keeps the
    /// pool to one page.
    pub filt_pages: u8,
    /// The song file's basename, for the report's first line and the records map.
    pub song_name: String,
    /// Instruments to cut a record for although no note plays them: the editor's audition set,
    /// so a composer can hear an instrument before placing it. The preview's stopped transport
    /// only -- never an export, and `play` restages without it, so song playback stays the
    /// export's image.
    pub audition: Vec<u8>,
    /// Assemble the tie (`TIE`) although no note ties: the editor's play-along legato, whose live
    /// tie enters the player's own `chan_tick.tie`. Under the same rule as `audition` -- the
    /// stopped transport and a take, never song playback and never an export.
    pub live_tie: bool,
    /// The vibrato stick's preset, as a Vibrato command's on-disk operands:
    /// two command rows no step names -- the preset, and CMD_FX kind 0, the return to the
    /// instrument's own vibrato -- which the host runs on the voices a live note sounds
    /// (`Packed::live_rows`). Under the same rule as `audition`.
    pub live_vib: Option<[u8; 2]>,
    /// A region of the arp pool for each voice the host writes a held chord into, and a command row
    /// entering it, for the editor's Arp play-along (`Packed::live_arp`). Under the same rule as
    /// `audition`.
    pub live_arp: bool,
    /// CMD_BND: every bend line crawls one frequency unit a call, so a run of the image shows each
    /// frame the player gives a line (`image::build_caps` measures them into `bend_frames`).
    pub bend_probe: bool,
    /// CMD_BND: the effect calls each line -- keyed (voice, the tick it leaves) -- really gets,
    /// and where the voice is when it first moves, measured off a probe image. Without them a line
    /// is rated from the song's tick lengths, which miss the frames the player skips: the fetch
    /// before every event, a hard restart's window, a note's own wave rows, a tempo change.
    pub bend_frames: Option<std::sync::Arc<bend::Measured>>,
    /// CMD_BND: the lines themselves, where the song is an export's cut of a longer one: the whole song's,
    /// which can run in from before the cut and out past its end, and whose calls its own swing counts.
    pub bend_lines: Option<std::sync::Arc<bend::Lines>>,
    /// The same for the Fused glide rule's slides, by (voice, tick), whose curves leave from the note before.
    pub fused_slides: Option<std::sync::Arc<HashMap<(usize, u32), fuse::Fused>>>,
    /// Measure `bend_frames` where the song has bend lines. Off only for a restage in the middle
    /// of a gesture, which is rated from the estimate and restaged exactly when the gesture ends.
    pub exact_bends: bool,
    /// The loop point and the end every voice wraps between, together, where they are not the
    /// song's own top and last clip's end -- the export of a song whose loop is on, whatever Last
    /// clip wins says (`Song::export_cut`, `export::link_in`).
    pub song_loop: Option<(u32, u32)>,
    /// ...and where that export starts past the top: the sticky commands in force at its start
    /// point, as (voice, [type, p1, p2]) in the order they played, which its `init` runs before the
    /// first tick (`START_ROWS`), and the ticks its swing had run there since it last began
    /// (`START_PHASE`). Empty and 0 everywhere else.
    pub start: Vec<(u8, [u8; 3])>,
    pub swung: u32,
    /// ...the shortest tick of the whole song, which its gate leads keep to wherever it lies.
    pub shortest_tick: Option<u32>,
    /// ...and that the whole song runs its filter after the voices (`FILT_LAST`), which an export of a stretch
    /// with no filter program in it would not: what a command or an instrument there sets of the filter or the
    /// volume would reach the chip a call later.
    pub filt_after: bool,
    /// The notes, as (voice, tick), that go on with the instrument of the note before them though a cut of
    /// their clip comes between the two (`Song::held_at`): a piece of a clip names its first note's
    /// instrument, which under `INS_ROUTE` would route the filter again (`INS_HELD`).
    pub held: Vec<(u8, u32)>,
    /// What each voice's Note start switches are set to at that start (`nst`, `Song::switched_at`).
    pub switched: [u8; 3],
    /// ...and what else the song played to that start leaves the player, with what the image has to
    /// have for it (`export::start_state`).
    pub start_state: StartState,
    pub start_needs: Vec<StartNeed>,
    /// ...the voices it is in the middle of something on, which have nothing to read on the frames ahead
    /// of the start: `init` reads theirs. And how many frames those are (`Packed::start_lead`), where the song says.
    pub start_held: [bool; 3],
    pub start_lead: Option<u8>,
}

/// The bytes the `init` of an export that starts past the song's top puts in once it has seated the
/// voices, each an offset and the byte: into the state region, into `play`'s own operands from `play`,
/// and the chip's registers (`START_STATE`, `START_PLAY`, `START_CHIP`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartState {
    pub state: Vec<(u8, u8)>,
    pub play: Vec<(u8, u8)>,
    pub chip: Vec<(u8, u8)>,
}

/// What an export that starts past the song's top needs packed for its start alone: what the song is in
/// the middle of there and nothing in the exported stretch has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartNeed {
    /// an instrument, as if a note played it
    Instr(u8),
    /// a command, for the program it points at or the effect it starts
    Cmd([u8; 3]),
    /// a slide: its effect (2, 3 or 6) and its rate, a speed-table entry
    Slide(u8, (u8, u8)),
    Line(bend::Line),
    /// the code path that moves a cutoff program's jumps with a command on its note's step (`CUT_START`)
    CutStart,
    /// the cutoff pool's page its filter program is on, where `init` leaves the walker on the other
    Page(u8),
}

impl StartState {
    /// Each list as (the define that counts it, its two sections, the list).
    fn lists(&self) -> [(&'static str, [&'static str; 2], &[(u8, u8)]); 3] {
        [("START_STATE", ["start_at", "start_to"], &self.state),
         ("START_PLAY", ["play_at", "play_to"], &self.play),
         ("START_CHIP", ["chip_at", "chip_to"], &self.chip)]
    }
}

impl Default for Opts {
    fn default() -> Opts {
        Opts {
            vibpark_stop: true, adsr: Adsr::Cadaver, compat: Compat::Auto, pw_seed: true, glide_fused: false, glide_auto: false, freq_gen: false, gen_addr: None, vib_pages: 2, filt_pages: 2,
            gstagger: false, fold: false, cut_step: 1, cmd_esc: false, clipstagger: false, low_raster: false, buffered: false, buffer_voice: false, cutoff_seed: CutoffSeed::Auto, filt_last: FiltLast::Auto, family: Family::Gt,
            blob_addr: 0x1000, zp: None, pad_trim: false, cmd_pad: 0, compact: false, state_addr: None,
            song_name: String::new(), audition: Vec::new(), live_tie: false, live_vib: None, live_arp: false,
            bend_probe: false, bend_frames: None, bend_lines: None, fused_slides: None, exact_bends: true, song_loop: None, start: Vec::new(), swung: 0,
            shortest_tick: None, filt_after: false, held: Vec::new(), switched: [0; 3], start_state: StartState::default(), start_needs: Vec::new(), start_held: [false; 3], start_lead: None,
        }
    }
}

impl Opts {
    /// The options a live song packs under: what the editor hands `pack3` on every edit, so the
    /// preview is packed exactly as the export is.
    ///
    /// Everything here is either read off the model or left to the packer. `family` comes from
    /// `params.origin`, the field that lets the origin survive a load (`family_of_json`'s
    /// presence rule reads the raw file and a `Song` cannot answer it, which is why `load_file`
    /// migrates `ORIGIN_UNSET` on the way in). `adsr` and `cutoff_seed` are `Auto`, which is the
    /// build default and resolves per origin inside the packer; the retry ladder sets `cmd_esc`
    /// and `cut_step` itself. `glide_auto` is on, which is what makes `params.glide_law` the song's
    /// answer rather than a CLI flag's: without it the editor's Glide rule selector moves and the
    /// image does not. A song asking for the fused glide rule under any but CensorEd's rules is
    /// refused in the packer's own words, which the settings page shows.
    /// The levers -- `fold`, `clipstagger`, `gstagger`, `freq_gen`, `cmd_esc` -- are read from the
    /// song, and default off there: a lever the model carries is read by the preview and the
    /// export, so the two cannot disagree, where a lever set on a command line would be read by one
    /// of them. The retry ladder still raises `cmd_esc` and `cut_step` on its own when a song needs
    /// it.
    pub fn for_song(song: &crate::song::Song, name: &str) -> Opts {
        Opts {
            adsr: Adsr::Auto,
            compat: Compat::Auto,
            cutoff_seed: CutoffSeed::Auto,
            glide_auto: true,
            // The packing scheme is the song's, not a CLI's: the preview and the export pack the
            // same way while a composer still chooses, since a lever read off the model is read
            // by both.
            freq_gen: song.params.pack_freq_gen != 0,
            fold: song.params.pack_fold != 0,
            clipstagger: song.params.pack_clipstagger != 0,
            gstagger: song.params.pack_gstagger != 0,
            low_raster: song.params.low_raster != 0,
            buffered: song.params.buffered_writes != 0,
            buffer_voice: song.params.buffer_form == 1,
            family: family_of_origin(song.params.origin),
            song_name: name.to_string(),
            ..Opts::default()
        }
    }
}

/// The routing nibble a SETF row is baked with: under filter rule 3 (GoatTracker's) the program's
/// own (`Lane::routing`); under rule 2 on a SidFactory2 or a SID-Wizard song likewise -- SF2's `$d417`
/// low nibble is the running program's channel bits | the per-voice mask, and the mask rides in
/// `flt_rout` (the song's `SONG_FILTER`, then `CMD_FROUTE`), so the row carries only the program's bits,
/// 0 included; otherwise the song's.
fn lane_routing(law: u8, family: Family, l: &Lane, song: u8) -> u8 {
    if program_routes(law, family) { l.routing & 0x0f } else { song }
}

/// The `Family` a song's origin binds: CensorEd's, SidFactory2's and SID-Wizard's for their own songs,
/// and GoatTracker's for everything else -- SIDbase's own songs among them, as an unset origin's. The
/// one origin -> `Family` table: the Settings page asks it rather than keeping a copy.
pub fn family_of_origin(origin: u8) -> Family {
    use crate::song::{ORIGIN_GT, ORIGIN_NATIVE, ORIGIN_SF2, ORIGIN_SIDBASE, ORIGIN_SW};
    match origin {
        ORIGIN_NATIVE => Family::Censored,
        ORIGIN_SF2 => Family::Sf2,
        ORIGIN_SW => Family::Sw,
        ORIGIN_GT | ORIGIN_SIDBASE => Family::Gt,
        _ => Family::Gt,
    }
}

/// The filter rule a song packs under: its own `filter_law`, or at 0 ("the origin's default") the
/// rule its origin's player follows -- CensorEd's owner voice (1), SidFactory2's and SID-Wizard's any
/// voice (2), GoatTracker's any voice with the program's routing (3). One resolver, read by the packer and
/// by the editor's routing row, so each origin follows its own rules.
///
/// A file with no origin keeps the rule it was saved under, which is 1: the SID-Wizard imports
/// carry none and load under GoatTracker's rules, and their importer routes in the song header
/// rather than on each program -- under GoatTracker's rule their armed programs route nothing.
/// `lib::with_origin` pins the same when it names a loaded file's origin, which is the editor's
/// door; this is every other.
pub fn filter_law_for(p: &crate::song::Params, family: Family) -> u8 {
    match p.filter_law {
        0 if p.origin == crate::song::ORIGIN_UNSET => 1,
        0 => match family { Family::Censored => 1, Family::Sf2 | Family::Sw => 2, Family::Gt => 3 },
        law => law,
    }
}

/// The cutoff seed a song packs under (`Params::cutoff_seed`: 1 head, 2 fold, 3 hold, 4 none), with
/// 0 resolved per origin. The head is CensorEd's alone: a sound's filter start published for a frame
/// ahead of its program, under the one pass band and routing a CensorEd song has. Elsewhere a note's
/// first filtered frame is its program's first value, with that program's filter control: hold on
/// a SidFactory2 song, none on a GoatTracker or a SID-Wizard one, whose filter tables anchor themselves
/// with their own set rows, and fold on a SIDbase one. A SIDbase curve may open on a ramp, which adds to the
/// running cutoff, so it takes that first value from the instrument's Start: unseeded, every key
/// carries on from where the last one left the cutoff and wraps past $ff.
pub fn cutoff_seed_for(p: &crate::song::Params, family: Family) -> u8 {
    match p.cutoff_seed {
        0 if family == Family::Censored => 1,
        0 if family == Family::Sf2 => 3,
        0 if p.origin == crate::song::ORIGIN_SIDBASE => 2,
        0 => 4,
        seed => seed,
    }
}

/// The bits a song's filter curves reach the chip in, 11 or 8 (`Params::cutoff_bits`: 1 = 8, 2 = 11),
/// with 0 resolved per origin: 11 for a SidFactory2 and a SID-Wizard song, whose drivers write $d415, and
/// for a SIDbase song; 8 everywhere else, as GoatTracker's player writes $d416 alone.
/// What the song asks for, not what binds: `FILT_LO` needs a program with a fraction to publish, and
/// low rastertime takes it away.
pub fn cutoff_bits_for(p: &crate::song::Params, family: Family) -> u8 {
    match p.cutoff_bits {
        1 => 8,
        2 => 11,
        _ if matches!(family, Family::Sf2 | Family::Sw) || p.origin == crate::song::ORIGIN_SIDBASE => 11,
        _ => 8,
    }
}

/// Whether a filter program's own routing reaches the chip under a (resolved) rule: GoatTracker's,
/// and SidFactory2's rule on a SidFactory2 song, whose programs carry their channel bits, or on a
/// SID-Wizard one, whose instruments each route their voice and whose programs add theirs to it.
pub fn program_routes(law: u8, family: Family) -> bool {
    law == 3 || (law == 2 && matches!(family, Family::Sf2 | Family::Sw))
}

/// A song's resolved filter rule and its `Family`, as the packer binds them.
pub fn filter_rule_of(song: &Song) -> (u8, Family) {
    let family = Opts::for_song(song, "").family;
    (filter_law_for(&song.params, family), family)
}

/// Whether a song packs under the compat axes (VIB_OFFSET + RT_SKIP 0) as the editor packs it,
/// which is what decides whether a generated vibrato keeps the ramp's gate sample.
pub fn compat_for_song(song: &Song) -> bool {
    Opts::for_song(song, "").family == Family::Censored
}

/// Whether a song packs under rules that carry the pulse width on from note to note (`Family::width_runs_on`)
/// as the editor packs it, which is what decides whether a generated pulse sweep folds its start into the
/// first step.
pub fn width_runs_on_for_song(song: &Song) -> bool {
    Opts::for_song(song, "").family.width_runs_on()
}

/// Whether a song packs under SidFactory2's rules, which decides the rule an instrument's table
/// vibrato plays by (VIB_SF2: the entry is a leg length and a shift) and so what its knobs mean.
pub fn sf2_family_for_song(song: &Song) -> bool {
    Opts::for_song(song, "").family == Family::Sf2
}

/// The frames a slide to a note moves on, from its note's tick on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlideFrames {
    /// every frame but each tick's own (`RT_SKIP 1`)
    NotTicks,
    /// every frame (`RT_SKIP 0`)
    Every,
    /// every frame but its note's own (`NOTE_LATE`)
    NotNotes,
}

/// Which of them a song's slides move on, whether or not it has one yet.
pub fn slide_frames_for_song(song: &Song) -> SlideFrames {
    let (p, family) = (&song.params, Opts::for_song(song, "").family);
    let ticks = family == Family::Censored
        || p.low_raster == 0 && (p.fx_tick0 == 2 || p.fx_tick0 != 1 && matches!(family, Family::Sf2 | Family::Sw));
    match ticks {
        false => SlideFrames::NotTicks,
        true if family == Family::Sw && p.low_raster == 0 => SlideFrames::NotNotes,
        true => SlideFrames::Every,
    }
}

/// Arpeggio lane (`params.arp_lane`): 1 off, 2 on, 0 the origin's default -- on for a SidFactory2
/// song and a SIDbase song, off for every other. The packer and the editor's tab strip both ask
/// this, so the tab a composer sees is the lane the player walks. A song that plays no arpeggio
/// packs the same image either way.
pub fn arp_lane_on(p: &crate::song::Params, family: Family) -> bool {
    match p.arp_lane {
        1 => false,
        2 => true,
        _ => family == Family::Sf2 || p.origin == crate::song::ORIGIN_SIDBASE,
    }
}

pub fn arp_lane_for_song(song: &Song) -> bool {
    arp_lane_on(&song.params, Opts::for_song(song, "").family)
}

/// Vibrato centring (`params.vib_centre`): 1 off, 2 on, 0 the origin's default -- off under
/// GoatTracker's and SID-Wizard's rules. The packer asks it for VIB_CENTRE and the vibrato generator for its
/// curve (`song::vibgen_rows`), so an odd leg swings the same way from either.
pub fn vib_centre_on(vib_centre: u8, family: Family) -> bool {
    match vib_centre { 1 => false, 2 => true, _ => !matches!(family, Family::Gt | Family::Sw) }
}

pub fn vib_centre_for_song(song: &Song) -> bool {
    vib_centre_on(song.params.vib_centre, Opts::for_song(song, "").family)
}

/// 1st Frame Arp (`params.arp_first`): 1 the arpeggio's first step as long as every other, 2 a frame
/// shorter, 0 the origin's default -- shorter for a SidFactory2 song, whose driver counts its
/// first row from the speed (`ARP_SF2`), as long as the rest for every other, as the lane draws it.
pub fn arp_first_short(arp_first: u8, family: Family) -> bool {
    match arp_first { 1 => false, 2 => true, _ => family == Family::Sf2 }
}

pub fn arp_first_short_for_song(song: &Song) -> bool {
    arp_first_short(song.params.arp_first, Opts::for_song(song, "").family)
}

/// The presence rule, read off the raw file: `adsr_sf2` absent = a GT import, 0 = a CensorEd
/// song, 1 = an SF2 import. `Params` gives the key a default, so the presence is lost by the time
/// a `Song` exists, which is why the model carries an origin field.
pub fn family_of_json(text: &str) -> Family {
    let v = serde_json::from_str::<serde_json::Value>(text).ok();
    // The origin field the importer writes decides first (song.rs ORIGIN_*: 1 CensorEd, 2 GT,
    // 3 SF2, 5 SIDbase, GoatTracker's rules, 6 SID-Wizard, and 4, SID-Wizard's number while its rules
    // were CensorEd's); a file without it (0, a file saved before the field existed) falls back to the
    // presence rule.
    match v.as_ref().and_then(|v| v.get("params")?.get("origin")?.as_u64()) {
        Some(1) | Some(4) => return Family::Censored,
        Some(2) | Some(5) => return Family::Gt,
        Some(3) => return Family::Sf2,
        Some(6) => return Family::Sw,
        _ => {}
    }
    match v.as_ref().and_then(|v| v.get("params")?.get("adsr_sf2")?.as_u64()) {
        None => Family::Gt,
        Some(0) => Family::Censored,
        Some(_) => Family::Sf2,
    }
}

/// A speed-table entry as the Vibrato's three record bytes: the rate as the phase machine's
/// compare value (leg - 2), the depth byte, and the delay with the "follows the note" flag in
/// bit 7. GoatTracker's entry is [compare, depth], bit 7 of the compare a note-relative depth of
/// `semitone >> depth`; SidFactory2's is [leg, shift], always note-relative and with no delay
/// (`delay` is GoatTracker's count, 1 = none). A following depth is `120 - 8 x shift` --
/// mantissa 8, a pure shift -- which is what keeps every import exact. The leg is 2..127: leg 1
/// has no compare value, and the rate byte's bit 7 is the flag.
pub fn vib_knobs(family: Family, e: (u8, u8), delay: u8) -> Result<(u8, u8, u8), String> {
    let (leg, follows, depth) = if family == Family::Sf2 {
        (e.0 as u32, true, e.1)
    } else {
        ((e.0 & 0x7f) as u32 + 2, e.0 & 0x80 != 0, e.1)
    };
    if !(2..=127).contains(&leg) {
        return Err(format!("a leg of {leg} frames (the Vibrato takes 2..127)"));
    }
    let depth = if follows {
        if depth > 15 {
            return Err(format!("a note-relative depth shifted {depth} times (the Vibrato takes 0..15)"));
        }
        120 - 8 * depth
    } else {
        depth
    };
    let delay = if family == Family::Sf2 {
        0
    } else {
        if delay > 128 {
            return Err(format!("a delay of {delay} frames (the Vibrato takes 1..128 as GoatTracker counts it)"));
        }
        delay.saturating_sub(1)
    };
    Ok((leg as u8 - 2, depth, delay | if follows { 0x80 } else { 0 }))
}

/// The Vibrato's values as the player can take them: a leg of 2..127,
/// a following depth of 0..127 (`vibstep` shifts `15 - (d >> 3)` times) and a delay of 0..127 (bit
/// 7 of the voice's delay byte is the follows flag). `vib_knobs` above is how an older file's
/// speed entry became these, on load (`Song::promote_vib_index`).
pub fn vib_values_ok(leg: u8, follows: bool, depth: u8, delay: u8) -> Result<(), String> {
    if !(2..=127).contains(&leg) {
        return Err(format!("a leg of {} (the Vibrato takes 2 to 127)", frames(leg as u32)));
    }
    if follows && depth > 127 {
        return Err(format!("a following depth of {depth} (the Vibrato takes 0 to 127)"));
    }
    if delay > 127 {
        return Err(format!("a delay of {} (the Vibrato takes 0 to 127)", frames(delay as u32)));
    }
    Ok(())
}

/// The axes the song binds, as `#define`s for the player.
#[derive(Clone, Debug, Default)]
pub struct Axes3 {
    pub hr_park: bool,
    /// SID-Wizard's Gate lead, its own notes' (`lead_is_the_coming_notes`): every note is read the voice's lead
    /// ahead, and one whose instrument has a lead of 1 gets its gate-off and its hard restart the frame
    /// before it. Bound where a played instrument has that lead
    pub goff_late: bool,
    /// ...and a note with no gate-off at all stops the pulse and the effect before it just the same
    pub legato_stop: bool,
    /// A late note: a `$b7 nn` on a note event, from a note step's delay (flag bits 1-3) -- its
    /// fetch, the hard restart in it and its tick's event all nn frames late.
    pub ndl: bool,
    pub wave_acc: bool,
    /// only an accumulating program's rows store into `v_note`: a song that also plays a program
    /// the switch is off on, one that moves (`Packed::acc_row`)
    pub wave_acc_row: bool,
    pub compat: bool,        // VIB_OFFSET + RT_SKIP 0
    pub adsr_sf2: bool,
    pub gate_first: bool,
    pub cmd2: bool,
    pub cmd_filter: bool,
    pub glide_fused: bool,
    /// a fused curve sits on the vibrato pool's second page (`GLIDE_FUSED2`, fx 7)
    pub glide_fused2: bool,
    /// a cutoff program sits on the cutoff pool's second page (`FILT_PAGES`, `ins_fpg`)
    pub filt_pages: bool,
    pub glide_default: bool,
    /// `params.filter_law` 2: any voice's armed instrument seizes the filter
    pub filter_any: bool,
    /// filter rule 3: the SETF rows carry their program's routing, no sticky merge
    pub filt_row_routing: bool,
    /// GT's -O1 pulse skip on every tick's gatetimer frame, GoatTracker's rule, paid for in cycles
    pub pulse_skip_tick: bool,
    /// GT -O1's pulse skip on the tick of a clip's last row, where GoatTracker's sequencer runs --
    /// a low rastertime optimization, off by default. Offered to any origin whose tick 0 runs no
    /// effect (not compat); `GOC_ARMS` can force it
    pub pulse_skip_seq: bool,
    /// GoatTracker's fetch-frame order in full -- the continuous effect runs on the fetch frame,
    /// the pulse is skipped on every tick's gatetimer frame -- GoatTracker's rule
    pub fx_on_fetch: bool,
    /// SidFactory2's rule: a `$7f` gate-off and a `$b4` key-on land on the tick frame, not the
    /// fetch (driver 11 runs `---` / `+++` at the row; the hard restart alone is early)
    pub gate_tick: bool,
    /// SID-Wizard's: the two land on the tick's own frame, where it runs the row and the register write
    /// is the same frame's -- `gate_tick`'s is the frame after
    pub gate_on_tick: bool,
    /// SID-Wizard's tick for a note that ties or slides: the row's commands and the waveform register
    /// and nothing else, so the voice's programs lose no step they should have had and the new pitch, or
    /// the slide's first step, is the next frame's. Bound where the song has a tie or a slide
    pub note_late: bool,
    /// The window that holds the pulse (`HrWindow::PulseHeld`): the pulse program stops for it (no
    /// TEST, the wave walks on), as SidFactory2's and SID-Wizard's own players hold their pulse walkers
    pub hr_pulse_hold: bool,
    /// SidFactory2's fetch frame: the fetching voice runs the pulse walker there (no effect).
    /// Driver 11 steps its pulse program on every frame and reads rows at the tick, so skipping
    /// the pulse on the fetch frame would put every program a frame late past its fetch
    pub pulse_on_fetch: bool,
    /// `HR_PULSE_HOLD`'s hold for every note's window, not only a hard-restarted one's -- both players
    /// skip the pulse in the window whatever the instrument's HR flag, so without it an
    /// `INSTR_NO_HR` instrument's outgoing program walks on. Bound only where a no-HR instrument
    /// exists, so a song without one keeps its image
    pub nohr_pulse_hold: bool,
    /// an `INSTR_ARP_WALK` record's pulse walks through the next note's window rather than
    /// holding (ins_gt bit 6). Brings `NOHR_PULSE_HOLD` with it, so the test sits at the one store
    /// every note passes
    pub arp_walk: bool,
    /// SidFactory2's phase conventions for the one Vibrato -- no phase reset on a
    /// frequency-setting wave row or a portamento row, and a commanded Vibrato restarts its phase
    /// where GoatTracker's carries it -- bound where an SF2 song carries a Vibrato
    pub vib_sf2: bool,
    /// Vibrato centring: a Vibrato with an odd leg takes a half
    /// step first, so its wobble is centred on the note (SidFactory2's) rather than one step low
    /// (GoatTracker's). `params.vib_centre` 1 off / 2 on / 0 the origin's default (off for a
    /// GoatTracker import); bound only beside a Vibrato
    pub vib_centre: bool,
    /// 1st Frame Arp's SidFactory2 rule: the arpeggio's first row lasts its speed in frames, a frame
    /// shorter than the rest, as driver 11 counts it. `params.arp_first` 1 as long as the rest / 2
    /// shorter / 0 the origin's default (shorter for SidFactory2's); bound only beside ARP_TAB
    pub arp_sf2: bool,
    /// Sticky ARP: an ARP's arpeggio is the voice's until the next ARP, which every note init tests
    /// for. `params.arp_sticky`; bound only where an ARP plays
    pub arp_sticky: bool,
    /// SidFactory2's effect rule: a CMD_FX-started effect waits one frame -- driver 11 dispatches a
    /// row's command after its effect has run, where `RT_SKIP 0` steps it on the command's own tick
    /// frame. `c_fx` sets bit 3 of v_fx and `fxtbl`'s entries 8-15 drop it. Only with `rt_skip0`:
    /// under `RT_SKIP 1` the tick frame skips the effect already
    pub fx_late: bool,
    /// The filter block runs after the three channel calls, which is driver 11's own order ($15d0
    /// falls into $15d6). It is what puts the seize on the right frame: a trigger sets the program
    /// mid-frame, so with the block first the seize is not seen until the next frame and
    /// `Seed::Hold`'s head row lands a frame after SF2's hold, running an SF2 song's cutoff program
    /// one frame late. Costs a `jmp` in, a `jsr` for the last call, a `jmp` back and an `rts` a
    /// frame; off under low rastertime, where the lag comes back
    pub filt_last: bool,
    /// The frame runs the voices 3, 2, 1, SID-Wizard's order: the last of them to start a filter program has it,
    /// so of notes that start together the lowest voice's does. Costs nothing. A pass of the Instruments
    /// multispeed, which starts no note, still runs them 1, 2, 3
    pub voices_down: bool,
    /// The cutoff's low three bits to `$d415`, which driver 11 publishes. Bound for a SidFactory2
    /// song where a placed cutoff program carries a fraction (`Pool::frac`), off under low
    /// rastertime; 18 c a call
    pub filt_lo: bool,
    /// `RT_SKIP 0` without `VIB_OFFSET`, SidFactory2's frame rule -- driver 11 runs the
    /// continuous effect on every frame but a triggering note's, where `RT_SKIP 1` (GT's) skips
    /// every tick and fetch frame. `compat` binds the pair; this is the half a SidFactory2 song
    /// wants alone
    pub rt_skip0: bool,
    /// a speed-table entry with bit 7 of its first byte: the rate is note-relative
    pub calcspeed: bool,
    /// an instrument with a `$fe`/`$ff` firstwave (gate only, the waveform kept)
    pub fw_keep: bool,
    /// Buffered writes (`params.buffered_writes`): every SID store lands in a 25-byte buffer and
    /// the next call copies it to the chip before anything else, so every register is written on
    /// the same cycle of every frame -- GoatTracker 2's full buffering
    pub buf_writes: bool,
    /// The copy runs $d400 up to $d418 rather than down (`BUF_UP`): the envelope after the gate, for
    /// the two write orders that put it there -- the order GoatTracker 2's alternative player copies
    /// in (`altplayer.s` `mt_copyregs`, 16 c a register where this is 15). Down is its normal loop
    pub buf_up: bool,
    /// The Per voice form of it (`BUF_VOICE`, `params.buffer_form` 1): no copy at the top of play; each
    /// voice's seven registers in one block once its work is done, the filter's four where they are
    /// made -- GoatTracker 2's Buffered SID-writes. BUF_UP picks its alternative player's block order
    pub buf_voice: bool,
    /// Multispeed's Instruments mode (`params.multispeed_mode` 1): play is called
    /// `Packed::multi` times a frame and its later calls are passes, the voices' lanes alone
    /// (`MULSPEED`). The schedule narrows a pass to the voices whose rates step on it (`MS_SCHED`,
    /// a voice between 1x and the calls a frame), a pass steps the Vibrato curve (`MS_VIB`) and the
    /// cutoff program with the voice that seized it (`MS_FILT`)
    pub mulspeed: bool,
    pub ms_sched: bool,
    pub ms_vib: bool,
    pub ms_filt: bool,
    /// The lanes' own rates (`ms_lanes`): a pass steps a voice in the rate class its note latched
    /// (`MS_CLASS`, tiers 2 and 3), and each walker in its own (`MS_LANES`, tier 3, where a record
    /// mixes rates)
    pub ms_class: bool,
    pub ms_lanes: bool,
    // the stripping code paths: behaviour-neutral, each one the code an event of this song
    // reaches; a build can force them on together (`ARMS=full`)
    pub hr: bool,            // a hard-restarting instrument exists
    pub nohr: bool,          // a no-HR instrument exists that still takes its gate-off
    pub legato_ins: bool,    // a legato instrument exists (INSTR_NO_GOFF): no gate-off, no hard restart
    pub cmd_ops: Vec<u8>,    // the opcodes with a command row (CMDS = any)
    pub glide: bool,         // a $b1/$b2 glide: fx 3, the chain
    pub tie: bool,
    pub accent: bool,
    /// a `$b4` key-on prefix exists (a hold step flagged $80)
    pub keyon: bool,
    pub transpose: bool,     // a $fe pair in an orderlist
    pub instr_esc: bool,     // a $b0 nn instrument prefix
    pub cmd_esc: bool,       // a $bf nn command prefix (a row past 64)
    pub ins_route: bool,     // an instrument routes the filter (gatetimer column bit 7; SF2's flag $20)
    pub ins_held: bool,      // ...and a cut's note names one it has already (`Opts::held`)
    pub swing: bool,         // the reload reads the table (else TEMPO_IMM)
    pub filter: bool,        // a cutoff program exists
    pub fx_cvib: bool,       // fx 5 exists
    pub fx_vib: bool,        // fx 1 / 4 exist
    pub fx_porta: bool,      // fx 2 / 6 exist
    /// a record carries an arp program (`song::ARP_SLOT`): the second pitch walker, its `atab`
    /// pool and the two `ins_arp*` columns. Blob-dependent, so forcing it on a song without one
    /// cannot assemble, as with `GLIDE`
    pub arp_tab: bool,
}

/// Does this opcode write state that outlives its own tick, and must therefore be replayed when
/// the transport jumps? Not a single compare against the first per-note opcode -- `CMD_CUTOFF`
/// is a global among the per-note commands -- so this is a membership test, in the packer's own
/// numbering (`CMD_NAMES`), where 16-21 are the lowered kinds.
///
/// `MARK` is excluded although it is a global: it is an event for the host's mailbox, not state, and
/// replaying a seek's worth of them would fire every mark the transport skipped. `FROUTE` is
/// included although it is a per-note opcode: it writes the sticky routing nibble `flt_rout`,
/// which survives its note like the cutoff does.
pub fn cmd_sticky(op: u8) -> bool {
    matches!(op, 1 | 2 | 3 | 6 | 12 | 19 | 21 | 32)
}

/// The `#define` name of a command's handler code path.
pub fn cmd_axis(op: u8) -> Option<&'static str> {
    Some(match op {
        1 => "CMD_TEMPO",
        2 => "CMD_VOL",
        3 => "CMD_FILTER",
        5 => "CMD_MARK",
        6 => "CMD_SWING",
        10 => "CMD_ADSR",
        12 => "CMD_CUTOFF",
        13 => "CMD_VIB",
        14 => "CMD_AD",
        15 => "CMD_SR",
        16 => "CMD_FX",
        17 => "CMD_FXP",
        18 => "CMD_RPP",
        19 => "CMD_RPF",
        20 => "CMD_FXRESET",
        21 => "CMD_FROUTE",
        22 => "CMD_VSKIP",
        23 => "CMD_VIBSET",
        24 => "CMD_BEND",
        25 | 26 => "CMD_BENDP",
        27 => "CMD_BENDL",
        28 => "CMD_ARP",
        29 => "CMD_ARPM",
        30 => "CMD_ARPCLR",
        31 => "CMD_ARPCLRM",
        32 => "CUT_START",
        33 => "CMD_ARP",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum OvrVal {
    Int(u32),
    Pair(u32, u32),
}

/// A folded-command variant's overrides, sorted by name.
pub(crate) type Ovr = Vec<(&'static str, OvrVal)>;

/// A record key: `(instrument, keep_f, gv[, ovr])`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct RecKey {
    ins: u8,
    keep_f: bool,
    gv: u8,
    ovr: Option<Ovr>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Rest,
    Clip,
}

#[derive(Clone)]
struct Entry {
    tr: u8,
    st: Vec<u8>,
    cl: Vec<u8>,
    t0: u32,
    kind: Kind,
}

/// A command row: (opcode, p1, p2) after the per-opcode resolution -- for SWING/TEMPO p1 is the
/// swing-table byte offset and p2 its length, for VIB p1 the vibrato cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CmdRow {
    pub op: u8,
    pub p1: u32,
    pub p2: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Cols {
    pub ad: Vec<u8>,
    pub sr: Vec<u8>,
    pub gt: Vec<u8>,
    pub fx: Vec<u8>,
    pub vparam: Vec<u8>,
    pub vdelay: Vec<u8>,
    pub fw: Vec<u8>,
    pub pulse: Vec<u8>,
    pub filt: Vec<u8>,
    pub wave: Vec<u8>,
    pub glide: Option<Vec<u8>>,
    /// the cutoff program's page per record (FILT_PAGES only)
    pub fpg: Option<Vec<u8>>,
    /// ARP_TAB only: the arp program's 1-based base row in `atab` (0 = this record has none),
    /// and the frames-1 it holds each row. The speed gets its own column rather than sharing a
    /// nibble, so no read site does arithmetic on the pair -- the old format's IP_ARP/IP_ARPSPD
    /// split for the same reason.
    pub arp: Option<Vec<u8>>,
    pub arpspd: Option<Vec<u8>>,
    /// the Vibrato's depth byte, a column only where a record or a
    /// command carries a Vibrato (FX_VIB): the rate is `vparam` (leg - 2) and the delay `vdelay`
    /// with the "follows the note" flag in its bit 7, for a record whose `fx` is 1
    pub vdepth: Option<Vec<u8>>,
    /// MS_CLASS alone: each record's rate class, `MS_VOICE` for its voice's (tier 2)
    pub rc: Option<Vec<u8>>,
    /// MS_LANES: each record's rate profile, an index into the `ms_p*` sections (tier 3)
    pub rprof: Option<Vec<u8>>,
    /// NST_ON: what each record's instrument has itself, in the two bits `nst_cls` reads -- no gate-off, no
    /// hard restart (`nst::GOFF_OFF`, `nst::HR_OFF`)
    pub cls: Option<Vec<u8>>,
}

impl Cols {
    pub fn named(&self) -> Vec<(&'static str, &Vec<u8>)> {
        let mut v = vec![
            ("ins_ad", &self.ad), ("ins_sr", &self.sr), ("ins_gt", &self.gt), ("ins_fx", &self.fx),
            ("ins_vparam", &self.vparam), ("ins_vdelay", &self.vdelay), ("ins_fw", &self.fw),
            ("ins_pulse", &self.pulse), ("ins_filt", &self.filt), ("ins_wave", &self.wave),
        ];
        if let Some(g) = &self.vdepth {
            v.push(("ins_vdepth", g));
        }
        if let Some(g) = &self.glide {
            v.push(("ins_glide", g));
        }
        if let Some(g) = &self.fpg {
            v.push(("ins_fpg", g));
        }
        if let Some(g) = &self.arp {
            v.push(("ins_arp", g));
        }
        if let Some(g) = &self.arpspd {
            v.push(("ins_arpspd", g));
        }
        if let Some(g) = &self.rc {
            v.push(("ins_rc", g));
        }
        if let Some(g) = &self.rprof {
            v.push(("ins_rprof", g));
        }
        if let Some(g) = &self.cls {
            v.push(("ins_cls", g));
        }
        v
    }
}

// ---- the caps, named once --------------------------------------------------------------------
// Each is one constant read by its check and by the report's format string, so the two cannot
// drift apart.

/// A pool's cursor is one byte and 1-based, so row/byte 256 is unreachable: the merged wave
/// table, the pulse pool, and page 0 of the vibrato and cutoff pools.
pub const CAP_POOL: usize = 255;
/// `$fe`/`$ff` are the orderlist's own marks, so a sequence index stops at 254.
pub const CAP_SEQS: usize = 254;
/// The stream's command index is 6 bits; `cmd_esc` ($bf nn) widens it to a byte.
pub const CAP_CMD: usize = 64;
pub const CAP_CMD_ESC: usize = 255;
/// A command row names a speed-table entry in a byte, and a pitch-bend line on the frequency code
/// path adds two (its rate and its end).
pub const CAP_SPD: usize = 255;
/// A pitch line's or a layered line's row names its record in a byte (`CMD_BENDP`, `CMD_BENDL`).
pub const CAP_BEND_RECS: usize = 255;
/// `v_olpos` is one byte.
pub const CAP_OL: usize = 255;
/// The swing tables lead the blob and are page-aligned.
pub const CAP_SWING: usize = 256;
/// The arp pool's cursor is one byte and 1-based, as every other pool's is.
pub const CAP_ARP: usize = 255;
/// The cells of a live arpeggio's region (`Opts::live_arp`): the most keys a held chord arpeggiates.
pub const LIVE_ARP_CELLS: usize = 16;
/// Reported and never refused: 64 is where the command fold stops minting variants
/// (`recs.len() >= 64` below), not a limit the packer enforces -- nothing stores the record count
/// in a byte and the stream's instrument prefix escapes past 15, so a song with more records
/// packs and plays. A view that drew this as a wall would be wrong.
pub const CAP_RECS: usize = 64;

/// One capped table, as a composer has to see it: how full, against what, and who filled it.
///
/// Built at the check point and not from `Packed`, because the song that needs a caps report is
/// exactly the song `lower` refuses -- and a refusal returns no `Packed` at all.
#[derive(Clone, Debug)]
pub struct CapTable {
    /// the name the refusal uses, so the two cannot drift apart
    pub name: &'static str,
    pub used: usize,
    pub cap: usize,
    /// "rows", "bytes", "sequences", "records"
    pub unit: &'static str,
    /// a budget the packer reports and never refuses on (`CAP_RECS`)
    pub soft: bool,
    /// the distinct placements in placement order (by base), which is the order the refusal
    /// lists them in; a view wanting the biggest first sorts its own copy
    pub by: Vec<CapPlace>,
}

/// One placement inside a capped table.
#[derive(Clone, Debug, Default)]
pub struct CapPlace {
    /// 1-based first row/byte -- or the voice number, for the per-voice orderlists
    pub base: usize,
    pub len: usize,
    /// every record's instrument sharing this window. The pools and the merged wave table dedup
    /// by exact content, so several records can name one window and a sum over records would
    /// count those rows once per record; an empty list is a program a command placed, which no
    /// record owns and which a view keyed on instruments alone would draw as nobody's.
    pub instrs: Vec<u8>,
    /// where the song plays what no instrument owns, in song order: a sequence's placements, a
    /// command row's uses, a swing program's commands, a voice's orderlist entries
    pub uses: Vec<CapUse>,
    /// a sequence's own bytes, its end mark included; 0 in every other table
    pub bytes: usize,
}

/// One place the song plays a packed thing, so the report leads back to what was written there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CapUse {
    /// 0-2
    pub voice: u8,
    /// the absolute tick it plays from
    pub tick: u32,
    /// the arrangement index of the clip whose piece holds that tick; None in a gap between clips
    pub clip: Option<usize>,
    /// the command as the song stores it, where it is one; None for a pitch bend's line, and in
    /// the tables that hold no commands
    pub cmd: Option<(u8, u8, u8)>,
    /// written on the voice's automation lane rather than in a clip
    pub auto: bool,
}

/// What every capped table holds, and who filled it.
#[derive(Clone, Debug, Default)]
pub struct Caps {
    pub tables: Vec<CapTable>,
}

impl Caps {
    /// The table that overflowed, if one did -- the packer refuses on the first of these in the
    /// order the checks run, so this reports the same table the message names.
    pub fn over(&self) -> Option<&CapTable> {
        self.tables.iter().find(|t| !t.soft && t.used > t.cap)
    }

    pub fn get(&self, name: &str) -> Option<&CapTable> {
        self.tables.iter().find(|t| t.name == name)
    }
}

impl CapTable {
    /// The placement holding `row` (1-based), which is what a refusal quotes: the row that
    /// crossed the cap belongs to somebody, and naming them is the whole point of the report.
    pub fn at(&self, row: usize) -> Option<&CapPlace> {
        self.by.iter().find(|p| row >= p.base && row < p.base + p.len)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Sizes {
    pub wave_rows: usize,
    pub pulse: usize,
    pub vib: usize,
    pub filt: usize,
    pub arp: usize,
    pub spd: usize,
    pub instr: usize,
    pub cmd_rows: usize,
    pub seqs: usize,
    pub seq_bytes: usize,
    pub ol: usize,
    pub swing: usize,
    pub total: usize,
}

/// The packed song: every section, the song's scalars, the axes and the reports.
#[derive(Clone, Debug)]
pub struct Packed {
    pub song_name: String,
    pub blob_addr: u16,
    pub zp: Option<u8>,
    /// the compact layout's levers, as `Opts` documents them
    pub pad_trim: bool,
    pub cmd_pad: u16,
    pub compact: bool,
    pub state_addr: Option<u16>,
    pub wt_l: Vec<u8>,
    pub wt_r: Vec<u8>,
    pub ptab: Vec<u8>,
    /// ARP_TAB only: the arp programs, one pool, 1-based. Empty on every song that binds no
    /// arp lane -- by default, every song but a SidFactory2 one.
    pub atab: Vec<u8>,
    pub vtab: Vec<u8>,
    pub ftab: Vec<u8>,
    pub spd_l: Vec<u8>,
    pub spd_r: Vec<u8>,
    /// CMD_BENDP: each pitch line's record -- its step, its K and the word it lands on -- 1-based
    /// and interned, laid out as the six `bnp_` columns only where the song has one.
    pub bnp: Vec<[u16; 3]>,
    /// CMD_BENDL (Layered pitch): each line's record -- its rate (16.8, signed, 24 bits), the
    /// offset it lands on and its calls -- 1-based and interned, as the seven `bnl_` columns only
    /// where the song has one.
    pub bnl: Vec<[u32; 3]>,
    pub cols: Cols,
    pub cmd_rows: Vec<CmdRow>,
    pub swing_tabs: Vec<u8>,
    pub seqs: Vec<Vec<u8>>,
    pub ols: [Vec<u8>; 3],
    /// The table the song plays. Under `freq_gen` the blob ships zeros in its place and the player
    /// generates these bytes there.
    pub freq_lo: Vec<u8>,
    pub freq_hi: Vec<u8>,
    pub freq_gen: bool,
    pub gen_addr: Option<u16>,
    pub hr_ad: u8,
    pub hr_sr: u8,
    pub firstnohr: u8,
    /// the first legato record (`LEGATO_INS`): legato records sort after every other record
    pub firstlegato: u8,
    /// WAVE_ACC_ROW: the merged wave table's first row of an accumulating program (1-based); every
    /// program before it is read as offsets from the note. 0 without the arm.
    pub acc_row: u8,
    pub g: u8,
    pub g_voice: [u8; 3],
    pub owner: u8,
    pub filter: u8,
    pub ftype: u8,
    pub vol: u8,
    pub swing0: u8,
    pub swing0_len: u8,
    pub axes: Axes3,
    pub sizes: Sizes,
    pub report: String,
    /// the song's origin and per-song settings as bound, written to settings.txt rather than
    /// report.txt
    pub settings: String,
    /// calls to `play` per frame (the raw manifest's `calls_per_frame`, the `.sid`'s CIA stub).
    /// Under the Instruments mode the voices' rates' least common multiple, and only the frame's
    /// first call steps the song (`axes.mulspeed`)
    pub multi: u8,
    /// MULSPEED: the voices a pass steps, a bit a voice (`MS_VOICES`, every frame's seed of the
    /// passes' set: the voices at the full rate, or all three under the schedule)
    pub ms_voices: u8,
    /// MS_SCHED: per pass, indexed as the player counts them down (`ms_i`, so entry i is pass
    /// `multi - 1 - i`), the voices whose rates step on it
    pub ms_sched: Vec<u8>,
    /// MS_CLASS: per pass, indexed as `ms_sched` is, the rate classes that step on it; each voice's
    /// own class (`MS_VC0`-`MS_VC2`); and under MS_LANES the profiles `ins_rprof` names, a class a
    /// walker in `song::rate_walker`'s order (`MS_VOICE` for the voice's)
    pub ms_cls: Vec<u8>,
    pub ms_vcls: [u8; 3],
    pub ms_prof: Vec<[u8; 5]>,
    pub records: String,
    pub fused: Option<String>,
    /// The host's placement map -- where each record's programs sit in the shared flat
    /// tables and which authored lane row each cursor inside them names. Host-side data like the
    /// host index: no export reads it, nothing of it reaches the blob.
    pub places: place::PlaceMap,
    /// The instruments a note in the song plays -- the records an export carries, before any
    /// `Opts::audition` instrument is added. The editor marks every other instrument unused.
    pub placed: Vec<u8>,
    /// What every capped table holds and who filled it. The same value a refused
    /// lowering hands back through `lower_caps`, so the caps view reads one shape either way.
    pub caps: Caps,
    /// CMD_BND: every bend line lowered, which a probe run of the image is measured against, and the
    /// rows that play them.
    pub bend_spans: Vec<bend::Span>,
    pub bend_lines: bend::Lines,
    /// The Fused glide rule's slides, by (voice, tick).
    pub fused_slides: HashMap<(usize, u32), fuse::Fused>,
    /// `Opts::live_vib`'s two command rows: the preset's and the return's.
    pub live_rows: Option<(u8, u8)>,
    /// `Opts::live_arp`'s, a voice: the command row entering it, and its region's first cell in the
    /// arp pool (1-based, as the player's cursor).
    pub live_arp: Option<[(u8, u8); 3]>,
    /// `Opts::start`'s rows as `init` runs them, (the voice's offset, the row) each (`START_ROWS`),
    /// the swing's index there (`START_PHASE`), and `Opts::start_state`.
    pub start_rows: Vec<u8>,
    pub start_phase: u8,
    pub start_state: StartState,
    /// The frames the first tick comes after, its notes fetched on them (`START_LEAD`), and the voices `init` fetches
    /// for instead (`START_HELD0` to `2`, `Opts::start_held`).
    pub start_lead: u8,
    pub start_held: [bool; 3],
    /// the song's shortest tick, in frames
    pub shortest_tick: u32,
    /// `NDL`: how many frames late a note may be -- the shortest tick less one less the longest
    /// gatetimer, past which `lower` refuses one.
    pub ndl_room: u32,
    /// CUT_START: each cutoff command whose move takes a jump of its note's program past $00 or
    /// $ff, where the player's byte wraps. Host-side, for the editor to warn about.
    pub cut_wraps: Vec<CutWrap>,
    /// The Note start commands, as the streams' prefixes have them.
    pub nst: nst::Nst,
}

/// A cutoff command on a restarting note (CUT_START) whose move wraps one of its program's jumps:
/// the voice it runs on, its tick, the note's instrument, the command's value and the instrument's
/// Start it replaces, the first jump that wraps and where that jump lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CutWrap {
    pub voice: u8,
    pub tick: u32,
    pub instr: u8,
    pub cutoff: u8,
    pub start: u8,
    pub jump: u8,
    pub lands: u8,
}

/// One section of the blob in layout order: its label, its bytes (an empty table is one $00
/// byte), and whether it is page-aligned.
pub struct Section {
    pub label: String,
    pub bytes: Vec<u8>,
    pub align: bool,
    pub off: usize,
}

/// `GOC_TRIM="label=start:len,..."`: a per-song section trim, for a build that has to fit a fixed
/// hole. The bytes a song never reads are measured outside the packer and named here; nothing
/// derives them, and nothing here checks that the trimmed bytes were dead -- only comparing the
/// build write for write against the untrimmed one can show that.
fn goc_trim(label: &str) -> Option<(usize, usize)> {
    let spec = std::env::var("GOC_TRIM").ok()?;
    for item in spec.split(',') {
        let (name, range) = item.split_once('=')?;
        if name != label {
            continue;
        }
        let (start, len) = match range.split_once(':') {
            Some((a, b)) => (a.parse().expect("GOC_TRIM start"), b.parse().expect("GOC_TRIM len")),
            None => (0, range.parse().expect("GOC_TRIM len")),
        };
        return Some((start, len));
    }
    None
}

fn pylist<T: std::fmt::Display>(xs: &[T]) -> String {
    let inner: Vec<String> = xs.iter().map(|x| x.to_string()).collect();
    format!("[{}]", inner.join(", "))
}

fn nonempty(v: &[u8]) -> Vec<u8> {
    if v.is_empty() { vec![0] } else { v.to_vec() }
}

/// The calls a song starts ahead of its first tick, whose notes are fetched by gatetimers of up to `gate`, so that they
/// have their hard restart too: whole frames of `calls`, which leaves the ticks of a multispeed song on the calls of a
/// frame they would come on with none ahead. An export from the loop's start is put as the song stands there, in a tick of
/// at least `room` calls, and has no more than that holds.
pub(crate) fn start_lead(gate: u8, calls: u8, room: Option<u32>) -> u8 {
    Some(gate.next_multiple_of(calls)).filter(|&w| room.is_none_or(|r| (w as u32) < r)).unwrap_or(gate)
}

/// Multispeed's Instruments mode: the calls a frame and the passes' voices for
/// three voice rates -- (calls, the voices every pass steps, the schedule). The calls are the rates'
/// least common multiple, refused above 16; a voice at rate r steps on pass p (1 .. calls-1) when p
/// is a multiple of calls / r, so a voice at 1x steps on none. When every voice runs at 1x or at the
/// full rate the set is a constant; otherwise it is a schedule, one byte a pass in the order the
/// player counts its passes down (`ms_i`: entry i is pass calls - 1 - i), over every voice.
pub fn ms_plan(rates: [u8; 3]) -> Result<(u8, u8, Vec<u8>), String> {
    if let Some(v) = rates.iter().position(|&r| r == 0 || r > 16) {
        return Err(format!("voice {}'s rate is {}x: a voice's lanes step 1 to 16 times a frame", v + 1, rates[v]));
    }
    let gcd = |mut a: u32, mut b: u32| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let calls = rates.iter().fold(1u32, |l, &r| l / gcd(l, r as u32) * r as u32);
    if calls > 16 {
        return Err(format!("the voices' rates {}x, {}x and {}x need {calls} calls a frame: the player takes 16 at most",
                           rates[0], rates[1], rates[2]));
    }
    let set = |pass: u32| rates.iter().enumerate()
        .filter(|(_, &r)| pass % (calls / r as u32) == 0)
        .fold(0u8, |m, (v, _)| m | 1 << v);
    if rates.iter().all(|&r| r == 1 || r as u32 == calls) {
        return Ok((calls as u8, set(1), Vec::new()));
    }
    Ok((calls as u8, 7, (0..calls - 1).map(|i| set(calls - 1 - i)).collect()))
}

/// A walker in its voice's class, in a record's class or a profile: bit 7, above every class bit.
pub const MS_VOICE: u8 = 0x80;

/// One record as the lane rates see it: its instrument's rates (`Song::instr_rates`, 0 = the
/// voice's) and the walkers that can run on its notes -- its own programs, a command in the song
/// that starts one, or (the pulse) one a note before it left running -- both in
/// `song::rate_walker`'s order. A walker steps at the rate of the instrument sounding on its voice.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MsRec {
    pub rates: [u8; 5],
    pub runs: [bool; 5],
}

/// The Instruments multispeed with the lanes' own rates: the code path the song takes and what it
/// reads. Tier 1, no record runs a walker at a rate of its own: `ms_plan`'s voice set and
/// schedule. Tier 2, every record runs all its walkers at one rate: a class a note. Tier 3, a
/// record mixes them: a class a walker. A class is a rate above 1x something steps at, one bit
/// each in rate order; 1x has none, since it steps on no pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MsLanes {
    pub calls: u8,
    pub tier: u8,
    /// tier 1: `ms_plan`'s voices and schedule
    pub voices: u8,
    pub sched: Vec<u8>,
    /// tiers 2 and 3: per pass, as the player counts them down, the classes that step on it
    pub cls: Vec<u8>,
    /// tiers 2 and 3: each voice's own class
    pub vcls: [u8; 3],
    /// tier 2: each record's class (`MS_VOICE`: its voice's); tier 3: each record's profile
    pub rec: Vec<u8>,
    /// tier 3: the profiles, a class a walker in `rate_walker`'s order
    pub prof: Vec<[u8; 5]>,
}

pub fn ms_lanes(voice_rates: [u8; 3], recs: &[MsRec]) -> Result<MsLanes, String> {
    let (vcalls, voices, sched) = ms_plan(voice_rates)?;
    let own: BTreeSet<u8> = recs.iter()
        .flat_map(|m| (0..5).filter(move |&w| m.runs[w] && m.rates[w] != 0).map(move |w| m.rates[w]))
        .collect();
    if own.is_empty() {
        return Ok(MsLanes { calls: vcalls, tier: 1, voices, sched, ..Default::default() });
    }
    if let Some(r) = own.iter().find(|&&r| r > 16) {
        return Err(format!("an instrument steps a lane {r} times a frame: the player takes 16 at most"));
    }
    let rates: BTreeSet<u8> = voice_rates.iter().copied().chain(own.iter().copied()).collect();
    let gcd = |mut a: u32, mut b: u32| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let calls = rates.iter().fold(1u32, |l, &r| l / gcd(l, r as u32) * r as u32);
    if calls > 16 {
        let list: Vec<String> = rates.iter().map(|r| format!("{r}x")).collect();
        return Err(format!("the voices' and the instruments' lane rates ({}) need {calls} calls a frame: the player takes 16 at most",
                           list.join(", ")));
    }
    let fast: Vec<u8> = rates.iter().copied().filter(|&r| r > 1).collect();
    let bit = |r: u8| fast.iter().position(|&x| x == r).map_or(0, |k| 1u8 << k);
    let class = |r: u8| if r == 0 { MS_VOICE } else { bit(r) };
    let cls = (0..calls - 1)
        .map(|i| fast.iter().filter(|&&r| (calls - 1 - i) % (calls / r as u32) == 0).fold(0u8, |m, &r| m | bit(r)))
        .collect();
    let vcls = voice_rates.map(bit);
    let alike = |m: &MsRec| {
        let mut v = (0..5).filter(|&w| m.runs[w]).map(|w| m.rates[w]);
        let first = v.next();
        v.all(|r| Some(r) == first)
    };
    let calls = calls as u8;
    if recs.iter().all(alike) {
        let rec = recs.iter().map(|m| (0..5).find(|&w| m.runs[w]).map_or(MS_VOICE, |w| class(m.rates[w]))).collect();
        return Ok(MsLanes { calls, tier: 2, voices: 7, cls, vcls, rec, ..Default::default() });
    }
    // a walker nothing can start never steps, so it takes no class and costs its voice no pass
    let mut prof: Vec<[u8; 5]> = Vec::new();
    let rec = recs.iter().map(|m| {
        let p: [u8; 5] = std::array::from_fn(|w| if m.runs[w] { class(m.rates[w]) } else { 0 });
        prof.iter().position(|&q| q == p).unwrap_or_else(|| {
            prof.push(p);
            prof.len() - 1
        }) as u8
    }).collect();
    Ok(MsLanes { calls, tier: 3, voices: 7, cls, vcls, rec, prof, ..Default::default() })
}

impl Packed {
    /// The calls a frame the song's tempo counts -- what `speed_counter` and every tick length are
    /// measured in: all of a frame's calls under the Whole player mode, where each is the whole
    /// player, and one under the Instruments mode, whose passes leave the tick alone.
    pub fn tempo_calls(&self) -> u8 {
        if self.axes.mulspeed { 1 } else { self.multi.max(1) }
    }

    /// About how many more pitch-bend lines the song has room for: the tightest of the tables a
    /// new line spends -- a command row each, with two speed-table entries on the frequency code
    /// path, or one record under Layered pitch (`layered`) or on the pitch code path (`pitch`, Bend
    /// lines: Pitch), where a line the pitch code path cannot hold takes the frequency code path's
    /// two entries instead. A floor, not a count: a line the same as one the song has shares its
    /// rows.
    pub fn bend_room(&self, layered: bool, pitch: bool) -> usize {
        let freq = CAP_SPD.saturating_sub(self.spd_l.len()) / 2;
        CAP_CMD_ESC.saturating_sub(self.cmd_rows.len()).min(if layered {
            CAP_BEND_RECS.saturating_sub(self.bnl.len())
        } else if pitch {
            freq.min(CAP_BEND_RECS.saturating_sub(self.bnp.len()))
        } else {
            freq
        })
    }

    /// The stride the instrument columns are laid out at (a song with no record still has a
    /// one-byte column, the empty-table byte).
    pub fn col_stride(&self) -> usize {
        self.cols.ad.len().max(1)
    }

    /// The blob's sections in layout order, with the offsets `layout` gives them. `cmd_lo/hi`
    /// carry `handlers`' addresses, or the opcode as a placeholder (low) and 0 (high).
    pub fn sections(&self, handlers: Option<&HashMap<u8, u16>>) -> Vec<Section> {
        let mut secs: Vec<Section> = Vec::new();
        let mut push = |label: &str, bytes: Vec<u8>, align: bool| {
            secs.push(Section { label: label.into(), bytes, align, off: 0 });
        };
        push("swing_tabs", nonempty(&self.swing_tabs), true);
        push("wtab_l", nonempty(&self.wt_l), false);
        push("wtab_r", nonempty(&self.wt_r), false);
        push("ptab", nonempty(&self.ptab), false);
        push("atab", nonempty(&self.atab), false);
        push("vtab", nonempty(&self.vtab), false);
        push("ftab", nonempty(&self.ftab), false);
        push("spd_l", nonempty(&self.spd_l), false);
        push("spd_r", nonempty(&self.spd_r), false);
        // only where a line plays straight in pitch, so every other song's layout is as it was
        if !self.bnp.is_empty() {
            for (name, w, hi) in [("bnp_slo", 0, false), ("bnp_shi", 0, true), ("bnp_klo", 1, false),
                                  ("bnp_khi", 1, true), ("bnp_qlo", 2, false), ("bnp_qhi", 2, true)] {
                push(name, self.bnp.iter().map(|r| if hi { (r[w] >> 8) as u8 } else { r[w] as u8 }).collect(), false);
            }
        }
        if !self.ms_sched.is_empty() {
            push("ms_sched", self.ms_sched.clone(), false);
        }
        if !self.ms_cls.is_empty() {
            push("ms_cls", self.ms_cls.clone(), false);
        }
        // the profiles column by column, the arpeggio's only where the song has one
        if !self.ms_prof.is_empty() {
            for (name, w) in [("ms_pw", 0), ("ms_pp", 1), ("ms_pf", 2), ("ms_pv", 3), ("ms_pa", 4)] {
                if w < 4 || self.cols.arp.is_some() {
                    push(name, self.ms_prof.iter().map(|p| p[w]).collect(), false);
                }
            }
        }
        if self.nst.used != 0 && !self.nst.direct {
            push("nst_and", nonempty(&self.nst.rows.iter().map(|o| o.keep).collect::<Vec<u8>>()), false);
            push("nst_or", nonempty(&self.nst.rows.iter().map(|o| o.set).collect::<Vec<u8>>()), false);
        }
        if !self.bnl.is_empty() {
            for (name, w, sh) in [("bnl_rfr", 0, 0), ("bnl_rlo", 0, 8), ("bnl_rhi", 0, 16), ("bnl_tlo", 1, 0),
                                  ("bnl_thi", 1, 8), ("bnl_clo", 2, 0), ("bnl_chi", 2, 8)] {
                push(name, self.bnl.iter().map(|r| (r[w] >> sh) as u8).collect(), false);
            }
        }
        // the start point's rows (`Opts::start`): the voice's offset and the row each, $ff after the last
        if !self.start_rows.is_empty() {
            push("start_rows", self.start_rows.iter().copied().chain([0xff]).collect(), false);
        }
        // ...and the bytes it puts in after them (`StartState`): where, and what
        for (_, [at, to], list) in self.start_state.lists() {
            if !list.is_empty() {
                push(at, list.iter().map(|x| x.0).collect(), false);
                push(to, list.iter().map(|x| x.1).collect(), false);
            }
        }
        for (name, col) in self.cols.named() {
            push(name, nonempty(col), false);
        }
        // seq_lo/hi need the streams' addresses: filled below once the offsets are known
        push("seq_lo", vec![0u8; self.seqs.len().max(1)], false);
        push("seq_hi", vec![0u8; self.seqs.len().max(1)], false);
        let mut streams = Vec::new();
        for s in &self.seqs {
            streams.extend_from_slice(s);
        }
        push("streams", nonempty(&streams), false);
        for v in 0..3 {
            push(&format!("ol{v}"), nonempty(&self.ols[v]), false);
        }
        // FREQ_GEN: zeros the size of the table, so every section after them sits where a shipped
        // table puts it, and they crunch to almost nothing; the player's `freq_gen` fills them in
        let gen = |t: &Vec<u8>| if self.freq_gen { vec![0; t.len()] } else { t.clone() };
        push("freq_lo", gen(&self.freq_lo), false);
        push("freq_hi", gen(&self.freq_hi), false);
        let (mut lo, mut hi, mut p1, mut p2) = (vec![0u8], vec![0u8], vec![0u8], vec![0u8]);
        for r in &self.cmd_rows {
            let addr = handlers.and_then(|h| h.get(&r.op).copied());
            match addr {
                Some(a) => {
                    lo.push((a & 0xff) as u8);
                    hi.push((a >> 8) as u8);
                }
                None => {
                    lo.push(r.op);
                    hi.push(0);
                }
            }
            p1.push(self.cmd_p1_byte(r));
            p2.push((r.p2 & 0xff) as u8);
        }
        push("cmd_lo", lo, false);
        push("cmd_hi", hi, false);
        push("cmd_p1", p1, false);
        push("cmd_p2", p2, false);
        // GOC_TRIM: bytes this song never reads, cut per section
        for s in secs.iter_mut() {
            if let Some((start, len)) = goc_trim(&s.label) {
                assert!(start + len <= s.bytes.len(), "GOC_TRIM {}: {start}+{len} past {} bytes", s.label, s.bytes.len());
                s.bytes = s.bytes[start..start + len].to_vec();
            }
        }
        // offsets (the first section at `swing_off`, the rest contiguous), then the two
        // sequence-address arrays
        let mut at = 0;
        for s in secs.iter_mut() {
            if s.align {
                at = self.swing_off();
            }
            s.off = at;
            at += s.bytes.len();
        }
        let streams_off = secs.iter().find(|s| s.label == "streams").map(|s| s.off).unwrap();
        let mut o = streams_off;
        let mut addrs = Vec::new();
        for s in &self.seqs {
            addrs.push(self.blob_addr as usize + o);
            o += s.len();
        }
        for s in secs.iter_mut() {
            if s.label == "seq_lo" {
                s.bytes = if addrs.is_empty() { vec![0] } else { addrs.iter().map(|a| (a & 0xff) as u8).collect() };
            } else if s.label == "seq_hi" {
                s.bytes = if addrs.is_empty() { vec![0] } else { addrs.iter().map(|a| ((a >> 8) & 0xff) as u8).collect() };
            }
        }
        secs
    }

    /// `cmd_p1` for one row: SWING/TEMPO rows carry the swing table's low address byte.
    fn cmd_p1_byte(&self, r: &CmdRow) -> u8 {
        if r.op == 1 || r.op == 6 {
            let base = self.blob_addr as usize + self.swing_off();
            ((base + r.p1 as usize) & 0xff) as u8
        } else {
            (r.p1 & 0xff) as u8
        }
    }

    /// Where the sections begin: the first page boundary at or after the blob's base. The swing
    /// section leads and so sits inside one page (`play.swld`'s one-byte base).
    pub fn swing_off(&self) -> usize {
        if self.compact {
            return 0;   // the tables at the blob's base; `export::link` holds the swing page rule
        }
        let start = self.blob_addr as usize;
        let page = (start + 255) & !255;
        page - start
    }

    /// The binary blob: every section at its offset. `handlers` fills `cmd_lo/hi`; without it
    /// the opcode placeholders stand.
    pub fn blob(&self, handlers: Option<&HashMap<u8, u16>>) -> Vec<u8> {
        let secs = self.sections(handlers);
        let mut out = Vec::new();
        for s in &secs {
            if out.len() < s.off {
                out.resize(s.off, 0);
            }
            debug_assert_eq!(out.len(), s.off, "section {} at its offset", s.label);
            out.extend_from_slice(&s.bytes);
        }
        out
    }

    /// The text form: `song_data.inc` in a plain label-and-`byte` grammar -- no directives but
    /// `align`, no comments but `//` -- laid out in the blob's own order so
    /// that, assembled at `BLOB_ADDR`, it is `blob()` byte for byte.
    pub fn song_data_inc(&self) -> String {
        let secs = self.sections(None);
        let mut f = String::new();
        let _ = writeln!(f, "// GENERATED by pack3 -- {} lowered into the player's blob, section by section", self.song_name);
        for s in &secs {
            if s.align && s.off != 0 {
                f.push_str("        align 256\n");   // the binary form padded to the page too
            }
            if s.bytes.is_empty() {
                continue;   // an empty section writes nothing, its label included
            }
            match s.label.as_str() {
                "cmd_lo" | "cmd_hi" => {
                    let _ = write!(f, "{}: byte $00", s.label);
                    for r in &self.cmd_rows {
                        let h = handler(r.op).expect("a routed opcode");
                        let _ = write!(f, ", ({}){}", h, if s.label == "cmd_lo" { "&255" } else { ">>8" });
                    }
                    f.push('\n');
                }
                "cmd_p1" => {
                    f.push_str("cmd_p1: byte $00");
                    for r in &self.cmd_rows {
                        if r.op == 1 || r.op == 6 {
                            let _ = write!(f, ", (swing_tabs+{})&255", r.p1);
                        } else {
                            let _ = write!(f, ", ${:02x}", r.p1 & 0xff);
                        }
                    }
                    f.push('\n');
                }
                "cmd_p2" => {
                    f.push_str("cmd_p2: byte $00");
                    for r in &self.cmd_rows {
                        let _ = write!(f, ", ${:02x}", r.p2 & 0xff);
                    }
                    f.push('\n');
                }
                "seq_lo" | "seq_hi" => {
                    let suffix = if s.label == "seq_lo" { "&255" } else { ">>8" };
                    let items: Vec<String> = (0..self.seqs.len()).map(|i| format!("(sq{i}){suffix}")).collect();
                    let _ = writeln!(f, "{}: byte {}", s.label, if items.is_empty() { "$00".to_string() } else { items.join(",") });
                }
                "streams" => {
                    if self.seqs.is_empty() {
                        write_table(&mut f, "streams", &[0], 20);
                    } else {
                        f.push_str("streams:\n");
                        for (i, sq) in self.seqs.iter().enumerate() {
                            write_table(&mut f, &format!("sq{i}"), sq, 20);
                        }
                    }
                }
                "swing_tabs" => {
                    write_table(&mut f, "swing_tabs", &s.bytes, 16);
                    f.push_str("swing_end:\n");
                }
                _ => write_table(&mut f, &s.label, &s.bytes, if s.label.starts_with("ol") { 20 } else { 16 }),
            }
        }
        f
    }

    /// The song's rule defines: the scalars the player reads by name (as immediates) and every axis
    /// that is a per-song rule rather than a reach. Name and value, in the order `song_defs.inc`
    /// writes them -- that file is rendered from this list rather than written twice.
    ///
    /// Why the split matters: c2 takes these as `#define`s and the in-process assembler takes them
    /// as symbol bindings, and the two builds must be the same player. One list, two renderings.
    pub fn law_defs(&self) -> Vec<(String, String)> {
        let mut d: Vec<(String, String)> = Vec::new();
        let mut put = |n: &str, v: String| d.push((n.into(), v));
        put("HR_AD", format!("${:02x}", self.hr_ad));
        put("HR_SR", format!("${:02x}", self.hr_sr));
        put("FIRSTNOHR", format!("{}", self.firstnohr));
        put("FIRSTLEGATO", format!("{}", self.firstlegato));
        put("ACC_ROW", format!("{}", self.acc_row));
        put("HR_G", format!("{}", self.g));
        put("SONG_FILTER", format!("${:02x}", self.filter));
        put("SONG_TYPE", format!("${:02x}", self.ftype));
        put("SONG_VOL", format!("${:02x}", self.vol));
        put("SWING0", format!("{}", self.swing0));
        put("SWING0_LEN", format!("{}", self.swing0_len));
        put("G_V0", format!("{}", self.g_voice[0]));
        put("G_V1", format!("{}", self.g_voice[1]));
        put("G_V2", format!("{}", self.g_voice[2]));
        put("START_LEAD", format!("{}", self.start_lead));
        put("OWNER", format!("{}", self.owner));
        put("MS_CALLS", format!("{}", self.multi.max(1)));
        put("MS_VOICES", format!("{}", self.ms_voices));
        if self.axes.ms_class {
            for (v, c) in self.ms_vcls.iter().enumerate() {
                put(&format!("MS_VC{v}"), format!("{c}"));
            }
        }
        // an export from the start point: rules and not stripping code paths, since `init` runs
        // them, and a build with every code path on would read a table no song placed
        if !self.start_rows.is_empty() {
            put("START_ROWS", "1".into());
        }
        if self.start_phase != 0 {
            put("START_PHASE", format!("{}", self.start_phase));
        }
        for (name, _, list) in self.start_state.lists() {
            if !list.is_empty() {
                put(name, format!("{}", list.len()));
            }
        }
        for (v, _) in self.start_held.iter().enumerate().filter(|h| *h.1) {
            put(["START_HELD0", "START_HELD1", "START_HELD2"][v], "1".into());
        }
        // the Note start commands: rules too, since the streams and the two tables are in their form
        for (name, v) in self.nst.defs() {
            put(name, format!("{v}"));
        }
        let a = &self.axes;
        for (on, name) in [
            (a.hr_park, "HR_PARK"), (a.goff_late, "GOFF_LATE"), (a.legato_stop, "LEGATO_STOP"), (a.wave_acc, "WAVE_ACC"),
            (a.wave_acc_row, "WAVE_ACC_ROW"),
        ] {
            if on { put(name, "1".into()) }
        }
        if a.compat {
            put("VIB_OFFSET", "1".into());
            put("RT_SKIP", "0".into());
        } else if a.rt_skip0 {
            put("RT_SKIP", "0".into());
        }
        for (on, name) in [
            (a.ndl, "NDL"),
            (a.adsr_sf2, "ADSR_SF2"), (a.gate_first, "GATE_FIRST"), (a.cmd2, "CMD2"), (a.cmd_filter, "CMD_FILTER"),
            (a.glide_fused, "GLIDE_FUSED"), (a.glide_fused2, "GLIDE_FUSED2"),
            (a.filt_pages, "FILT_PAGES"), (self.freq_gen, "FREQ_GEN"),
            (a.glide_default, "GLIDE_DEFAULT"), (a.filter_any, "FILTER_ANY"),
            (a.filt_row_routing, "FILT_ROW_ROUTING"), (a.pulse_skip_tick, "PULSE_SKIP_TICK"),
            (a.pulse_skip_seq, "PULSE_SKIP_SEQ"),
            (a.fx_on_fetch, "FX_ON_FETCH"), (a.gate_tick, "GATE_TICK"),
            (a.gate_on_tick, "GATE_ON_TICK"), (a.note_late, "NOTE_LATE"),
            (a.hr_pulse_hold, "HR_PULSE_HOLD"), (a.pulse_on_fetch, "PULSE_ON_FETCH"),
            (a.nohr_pulse_hold, "NOHR_PULSE_HOLD"), (a.arp_walk, "ARP_WALK"), (a.vib_sf2, "VIB_SF2"), (a.vib_centre, "VIB_CENTRE"), (a.arp_sf2, "ARP_SF2"), (a.arp_sticky, "ARP_STICKY"), (a.fx_late, "FX_LATE"), (a.filt_lo, "FILT_LO"), (a.filt_last, "FILT_LAST"), (a.voices_down, "VOICES_DOWN"),
            (a.calcspeed, "CALCSPEED"), (a.fw_keep, "FW_KEEP"),
            (a.buf_writes, "BUF_WRITES"), (a.buf_up, "BUF_UP"), (a.buf_voice, "BUF_VOICE"),
            (a.mulspeed, "MULSPEED"), (a.ms_sched, "MS_SCHED"), (a.ms_vib, "MS_VIB"), (a.ms_filt, "MS_FILT"),
            (a.ms_class, "MS_CLASS"), (a.ms_lanes, "MS_LANES"),
        ] {
            if on { put(name, "1".into()) }
        }
        // code paths forced on from the environment, for a per-song experiment only (NAME, or
        // NAME=VALUE for a numeric knob such as CMD_PAD)
        if let Ok(v) = std::env::var("GOC_ARMS") {
            for n in v.split(',').filter(|s| !s.is_empty()) {
                match n.split_once('=') {
                    Some((name, val)) => put(name, val.into()),
                    None => put(n, "1".into()),
                }
            }
        }
        // the compact layout's code half; a name GOC_ARMS already forced stands as forced
        for (on, name, val) in [(self.pad_trim, "PAD_TRIM", "1".to_string()),
                                (self.cmd_pad > 0, "CMD_PAD", self.cmd_pad.to_string())] {
            if on && !d.iter().any(|(n, _)| n == name) {
                d.push((name.into(), val));
            }
        }
        d.push(("BLOB_ADDR".into(), format!("${:04x}", self.blob_addr)));
        // The state region placed by the caller instead of at the player's own page - $0100:
        // player3.s derives STATE_ADDR from PLAYER_ADDR unless it is defined, so this moves the
        // reserved block and nothing else -- it emits no bytes, and what moves is the claim.
        if let Some(a) = self.state_addr {
            d.push(("STATE_ADDR".into(), format!("${a:04x}")));
        }
        // FREQ_GEN's generator: straight after the blob unless the layout places it. player3.s has
        // no default, since only the packer knows where the blob ends.
        if self.freq_gen {
            let end = self.sections(None).iter().map(|s| s.off + s.bytes.len()).max().unwrap_or(0);
            let a = self.gen_addr.unwrap_or(self.blob_addr.wrapping_add(end as u16));
            d.push(("GEN_ADDR".into(), format!("${a:04x}")));
        }
        d
    }

    /// The stripping code paths: the parts of the player this song actually reaches. Kept apart
    /// from the rules so a build can replace this block wholesale (`ARMS=full`).
    pub fn arm_defs(&self) -> Vec<(String, String)> {
        let a = &self.axes;
        let mut d: Vec<(String, String)> = Vec::new();
        for (on, name) in [
            (a.hr, "HR"), (a.nohr, "NOHR"), (a.legato_ins, "LEGATO_INS"), (!a.cmd_ops.is_empty(), "CMDS"), (a.glide, "GLIDE"),
            (a.tie, "TIE"), (a.accent, "ACCENT"), (a.keyon, "KEYON"), (a.transpose, "TRANSPOSE"),
            (a.instr_esc, "INSTR_ESC"), (a.cmd_esc, "CMD_ESC"), (a.ins_route, "INS_ROUTE"), (a.ins_held, "INS_HELD"),
            (a.swing, "SWING"), (a.filter, "FILTER"), (a.fx_cvib, "FX_CVIB"),
            (a.fx_vib, "FX_VIB"), (a.fx_porta, "FX_PORTA"), (a.arp_tab, "ARP_TAB"),
        ] {
            if on { d.push((name.into(), "1".into())) }
        }
        for &op in &a.cmd_ops {
            if let Some(name) = cmd_axis(op) {
                // CMD_FILTER is bound above, with flt_rout, by the song's filter commands; and the
                // pitch code path's two opcodes share one axis
                if name != "CMD_FILTER" && !d.iter().any(|(n, _)| n == name) {
                    d.push((name.into(), "1".into()));
                }
            }
        }
        d
    }

    /// `song_defs.inc`: the axes as `#define`s, plus the value defines the player reads by name.
    /// Rendered from `law_defs()` + `arm_defs()`; the first thirteen keep a fixed column alignment,
    /// which nothing reads.
    pub fn song_defs_inc(&self) -> String {
        let mut f = String::new();
        let _ = writeln!(f, "// GENERATED by pack3 from {} -- the gt-skeleton format", self.song_name);
        // The column widths, by name. Anything not here is written unpadded.
        let pad = |n: &str| -> usize {
            match n {
                "HR_AD" | "HR_SR" => 9,
                "FIRSTNOHR" | "HR_G" => 9,
                "SONG_FILTER" | "SONG_TYPE" | "SONG_VOL" => 11,
                "SWING0" | "SWING0_LEN" => 10,
                _ => 0,
            }
        };
        for (n, v) in self.law_defs() {
            let w = pad(&n);
            let _ = writeln!(f, "#define {:w$} {}", n, v, w = w.max(n.len()));
        }
        // the stripping code paths, after a line that marks them
        f.push_str("// the code paths this song reaches (player3.s's axes)\n");
        for (n, v) in self.arm_defs() {
            let _ = writeln!(f, "#define {n} {v}");
        }
        f
    }

    /// The assembler bindings for this song: the same axis set c2 gets as `#define`s, plus the
    /// address of every blob section the player names as an absolute operand.
    ///
    /// c2 learns the section addresses because the blob is assembled into the image and its
    /// labels resolve; the in-process assembler is handed them, so the blob can be poked at
    /// `BLOB_ADDR` and one assembled body can serve every edit that moves no section.
    pub fn binds(&self, player_addr: u16) -> Result<Vec<(String, i64)>, String> {
        let num = |v: &str| -> Result<i64, String> {
            match v.strip_prefix('$') {
                Some(h) => i64::from_str_radix(h, 16).map_err(|e| format!("`{v}`: {e}")),
                None => v.parse::<i64>().map_err(|e| format!("`{v}`: {e}")),
            }
        };
        let mut out = vec![("PLAYER_ADDR".to_string(), player_addr as i64)];
        for (n, v) in self.law_defs().into_iter().chain(self.arm_defs()) {
            out.push((n, num(&v)?));
        }
        if let Some(zp) = self.zp {
            out.push(("ZP".into(), zp as i64));
        }
        for sec in self.sections(None) {
            // a trimmed section's symbol keeps naming entry 0 of the untrimmed table, so every
            // `label,y` and `label-1,y` in the player resolves the entry it always did
            let back = goc_trim(&sec.label).map_or(0, |(start, _)| start) as i64;
            out.push((sec.label, self.blob_addr as i64 + sec.off as i64 - back));
        }
        Ok(out)
    }

    /// `sections.txt`: where `blob.bin`'s sections sit, as the packer states it -- the base, the
    /// command row count, then `label offset length` a section. A checker can fill in `cmd_lo/hi`
    /// and check c2's labels against it; the statement comes from the packer because one read
    /// back out of the image under test would be circular.
    pub fn sections_txt(&self) -> String {
        let mut f = format!("base ${:04x}\nncmd {}\n", self.blob_addr, self.cmd_rows.len());
        for s in self.sections(None) {
            let _ = writeln!(f, "{} {} {}", s.label, s.off, s.bytes.len());
        }
        f
    }

    /// `freq.inc`: the frequency table on its own, for the tools that read it; the image takes it
    /// from `song_data.inc`, where it is a section of the blob.
    pub fn freq_inc(&self) -> String {
        let mut f = String::from("// SIDbase note numbering (index n = GT note n-1); generated by pack3\n");
        write_table(&mut f, "freq_lo", &self.freq_lo, 16);
        write_table(&mut f, "freq_hi", &self.freq_hi, 16);
        f
    }

    /// Write every artefact into `dir`: the two `.inc` files, `freq.inc`, `blob.bin` (the
    /// placeholder form), `report.txt`, `records.txt` and, under GLIDE_FUSED, `fused.txt`.
    pub fn write_dir(&self, dir: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("song_defs.inc"), self.song_defs_inc())?;
        std::fs::write(dir.join("song_data.inc"), self.song_data_inc())?;
        std::fs::write(dir.join("freq.inc"), self.freq_inc())?;
        std::fs::write(dir.join("blob.bin"), self.blob(None))?;
        std::fs::write(dir.join("sections.txt"), self.sections_txt())?;
        std::fs::write(dir.join("report.txt"), &self.report)?;
        std::fs::write(dir.join("records.txt"), &self.records)?;
        std::fs::write(dir.join("settings.txt"), &self.settings)?;
        if let Some(fu) = &self.fused {
            std::fs::write(dir.join("fused.txt"), fu)?;
        }
        Ok(())
    }
}

/// A table in the text form: a label line, then `        byte $xx,...` lines of `per` values; an
/// empty table is one `$00`.
pub fn write_table(f: &mut String, label: &str, xs: &[u8], per: usize) {
    let _ = writeln!(f, "{label}:");
    if xs.is_empty() {
        f.push_str("        byte $00\n");
        return;
    }
    for chunk in xs.chunks(per) {
        let items: Vec<String> = chunk.iter().map(|x| format!("${x:02x}")).collect();
        let _ = writeln!(f, "        byte {}", items.join(","));
    }
}

/// The handler addresses out of a c2 `.sym` (`add_label ADDR .name` lines), by opcode.
pub fn handlers_from_sym(sym_text: &str) -> HashMap<u8, u16> {
    let mut by_name: HashMap<String, u16> = HashMap::new();
    for line in sym_text.lines() {
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.len() == 3 && p[0] == "add_label" {
            if let Ok(a) = u16::from_str_radix(p[1], 16) {
                by_name.entry(p[2].trim_start_matches('.').to_string()).or_insert(a);
            }
        }
    }
    let mut out = HashMap::new();
    // `CMD_NAMES` is the op space, so it is what bounds the range: a literal bound would silently
    // stop short of every handler added after it. The c2 build never calls this -- it resolves
    // `(c_adsr)&255` in the assembly instead -- so only the in-process image would show it.
    for op in 0u8..CMD_NAMES.len() as u8 {
        if let Some(h) = handler(op) {
            if let Some(&a) = by_name.get(h) {
                out.insert(op, a);
            }
        }
    }
    out
}

fn opts_out(st: &[u8]) -> bool {
    (0..st.len() / 4).any(|k| st[4 * k] != 0 && st[4 * k] != 0x60 && (st[4 * k + 1] & 0x40) != 0)
}

pub(crate) fn is_note(b: u8) -> bool {
    (1..=0x5f).contains(&b)
}

/// The swing table for one (speed, word): frames-1 per phase (four slots) and its length.
fn swing_table(speed: u8, word: u16) -> ([u8; 4], usize) {
    let n = (((word >> 12) & 15) as usize).min(4);
    let offs: [u16; 4] = std::array::from_fn(|i| (word >> (3 * i)) & 7);
    if n == 0 {
        return ([speed.wrapping_sub(1); 4], 1);
    }
    let tab: [u8; 4] = std::array::from_fn(|i| if i < n { (speed as u16 + offs[i]).wrapping_sub(1) as u8 } else { 0 });
    (tab, n)
}

/// The frames each tick lasts under a song's speed and swing word, one period of them: the tick
/// lengths a bend line is timed by.
pub fn tick_lens(speed: u8, swing: u16) -> Vec<u32> {
    let (tab, n) = swing_table(speed, swing);
    tab[..n].iter().map(|&t| t as u32 + 1).collect()
}

fn clip_place(seq: u8, v: usize, t: u32) -> String {
    format!(" in clip {seq:02X} (voice {}, tick {t})", v + 1)
}

/// Where voice `v` plays tick `t`, as a composer finds it: " in clip 2A (voice 1, tick 928)", or " on
/// voice 1 at tick 928" between clips.
fn tick_place(s: &Song, v: usize, t: u32) -> String {
    match s.segments(v).iter().find(|g| g.start <= t && t < g.start + g.len) {
        Some(g) => clip_place(s.arrangement[v][g.clip].seq, v, t),
        None => format!(" on voice {} at tick {t}", v + 1),
    }
}

/// Where a command first plays, as a composer finds it -- " in clip 2A (voice 1, tick 928)", or " at
/// tick 928 on the global automation lane" -- with the command. `hit` is handed its three bytes.
fn first_place(s: &Song, hit: impl Fn(&[u8]) -> bool) -> Option<(String, [u8; 3])> {
    let mut best: Option<(u32, String, [u8; 3])> = None;
    for v in 0..3 {
        for g in s.segments(v) {
            let seq = s.arrangement[v][g.clip].seq;
            let Some(c) = s.cmds.get(seq as usize) else { continue };
            let at = |k: u32| c.get(3 * (g.offset + k) as usize..).and_then(|x| x.get(..3)).filter(|x| hit(x));
            let Some((k, x)) = (0..g.len).find_map(|k| at(k).map(|x| (k, x))) else { continue };
            let t = g.start + k;
            if best.as_ref().map_or(true, |b| t < b.0) {
                best = Some((t, clip_place(seq, v, t), [x[0], x[1], x[2]]));
            }
        }
    }
    for (seat, evs) in s.automation.iter().enumerate() {
        for e in evs.iter().filter(|e| hit(&e[2..])) {
            let t = e[0] as u32 | (e[1] as u32) << 8;
            if best.as_ref().map_or(true, |b| t < b.0) {
                let lane = if seat == 3 { "the global automation lane".to_string() } else { format!("voice {}'s automation lane", seat + 1) };
                best = Some((t, format!(" at tick {t} on {lane}"), [e[2], e[3], e[4]]));
            }
        }
    }
    best.map(|b| (b.1, b.2))
}

/// The first place command `c` plays, or nothing where it plays nowhere the song can show.
fn cmd_place(s: &Song, c: [u8; 3]) -> String {
    first_place(s, |x| x == c).map_or(String::new(), |(at, _)| at)
}

fn frames(n: u32) -> String {
    format!("{n} frame{}", if n == 1 { "" } else { "s" })
}

/// A note as the editor names it: note 1 is C-0.
fn note_name(n: u8) -> String {
    const NAMES: [&str; 12] = ["C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-"];
    let n = n.saturating_sub(1);
    format!("{}{}", NAMES[(n % 12) as usize], n / 12)
}

fn swing_of(c: &[u8]) -> u16 {
    c[1] as u16 | (c[2] as u16) << 8
}

/// The refusal for a tick under two frames: the TMP or SWG that makes it, where it first plays, or
/// the song's own Tempo and Swing, and what to change. `step` is the swing step whose tick it is.
fn short_tick(s: &Song, speed: u8, word: u16, step: usize) -> String {
    let p = &s.params;
    // Whole player multispeed counts a tick in calls
    let unit = if p.multispeed_mode != 1 && p.multispeed > 1 { "call" } else { "frame" };
    let units = |n: u32| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let (tab, n) = swing_table(speed, word);
    let len = units(tab[step] as u32 + 1);
    let adds = |k: usize| (word >> (3 * k)) & 7;
    // a Swing of one step adds the same to every tick, which is no swing to a composer
    let swung = n > 1;
    let on = |which: String| match adds(step) {
        _ if !swung => String::new(),
        0 => format!(" on {which}, which adds nothing"),
        a => format!(" on {which}, which adds {}", units(a as u32)),
    };
    let k = step + 1;
    // a TMP of 0 is a 256-frame tick, so 1 is the least that plays where every step adds a frame
    let need = if (0..n).all(|k| adds(k) > 0) { 1 } else { 2 };
    let or_swing = |whose: &str| if swung && speed == 1 { format!(", or have every step of {whose} add at least {}", units(1)) } else { String::new() };
    let head = format!("a tick must last at least {}, and", units(2));
    if speed != p.speed {
        let at = first_place(s, |c| c[0] == crate::cmds::TEMPO && c[1] == speed).map_or(String::new(), |(at, _)| at);
        format!("{head} TMP {speed:02X}{at} makes it {len}{}. Raise that TMP to {need}{}.",
                on(format!("step {k} of the song's Swing")), or_swing("the song's Swing"))
    } else if word != p.swing {
        let at = first_place(s, |c| c[0] == crate::cmds::SWING && swing_of(c) == word).map_or(String::new(), |(at, _)| at);
        format!("{head} at the song's Tempo of {speed} the SWG{at} makes it {len}{}. Have every step of that SWG add at least {}, \
                 or raise the Tempo in Song settings to 2.", on(format!("its step {k}")), units(2u32.saturating_sub(speed as u32)))
    } else {
        format!("{head} the song's Tempo of {speed} makes it {len}{}. Raise the Tempo in Song settings to {need}{}.",
                on(format!("step {k} of its Swing")), or_swing("its Swing"))
    }
}

/// The refusal for a song that changes both its tempo and its swing by command: the first TMP and
/// the first SWG that do, where they play.
fn tempo_and_swing(s: &Song) -> String {
    let p = &s.params;
    let tmp = first_place(s, |c| c[0] == crate::cmds::TEMPO && c[1] != p.speed)
        .map_or("a TMP".to_string(), |(at, c)| format!("TMP {:02X}{at}", c[1]));
    let swg = first_place(s, |c| c[0] == crate::cmds::SWING && swing_of(c) != p.swing).map_or(String::new(), |(at, _)| at);
    format!("a song can change its tempo with TMP or its swing with SWG, not both, and this one has {tmp} and a SWG{swg}. \
             Remove the TMPs or the SWGs.")
}

/// `lower`, with the retry ladder a song over the command table's cap needs.
///
/// The ladder lives here rather than in the exporter: the editor packs the same song with the
/// same packer, so a preview that did not climb it would refuse songs the export accepts. One
/// statement of the rule, and both callers use it.
///
/// The steps, in order:
///   1. the command escape -- rows 65-255 as `$bf nn`, the cap 255 instead of the stream byte's
///      64 (+2 c on a direct command prefix, +11 c on an escaped one, on that song alone).
///   2. still over: the `CXY` cutoff rows rounded to a coarser step until the table fits.
/// The command fold is not a step: it stays an explicit lever (`Opts::fold`) and is not climbed
/// here.
///
/// `o` is updated to what actually packed, so a caller can report or re-use the binding; `note`
/// is called once per rung with the message the CLI prints.
pub fn lower_ladder(
    song: &Song,
    o: &mut Opts,
    note: &mut dyn FnMut(&str),
) -> Result<Packed, String> {
    lower_ladder_caps(song, o, note, &mut None)
}

/// `lower_ladder`, reporting the caps of the last rung it climbed -- which is the one whose
/// refusal the caller sees, and the only one whose numbers describe the image it would have got.
pub fn lower_ladder_caps(
    song: &Song,
    o: &mut Opts,
    note: &mut dyn FnMut(&str),
    caps: &mut Option<Caps>,
) -> Result<Packed, String> {
    let mut result = lower_caps(song, o, caps);
    if let Err(e) = &result {
        if e.contains("command rows > 64") && !o.cmd_esc {
            note(&format!("{e} -- retrying with the command escape (rows 65-255 as $bf nn)"));
            o.cmd_esc = true;
            result = lower_caps(song, o, caps);
        }
    }
    for step in [2u32, 4, 8, 16, 32, 64] {
        match &result {
            Err(e) if e.contains("command rows > ") => {
                note(&format!(
                    "{e} -- retrying with the cutoff rows quantized to a step of {step}"
                ));
                o.cut_step = step;
                result = lower_caps(song, o, caps);
            }
            _ => break,
        }
    }
    result
}

/// Lays a merged wave program out in one region of the table, or finds identical rows already
/// there, and returns its first row (1-based): `off` is the rows before the region, and a jump row's
/// target is written absolute.
fn wave_place(rows: &[wave::WRow], l: &mut Vec<u8>, r: &mut Vec<u16>, seen: &mut HashMap<Vec<wave::WRow>, usize>, off: usize) -> usize {
    if let Some(&b) = seen.get(rows) {
        return b;
    }
    let base = off + l.len() + 1;
    for &(a, c) in rows {
        l.push(a);
        r.push(if a != 0xff { c } else if c != 0 { (c as usize + base - 1) as u16 } else { 0 });
    }
    seen.insert(rows.to_vec(), base);
    base
}

/// Lower a song. `song` is the song as loaded (the sweeps are folded here).
pub fn lower(song: &Song, o: &Opts) -> Result<Packed, String> {
    lower_caps(song, o, &mut None)
}

/// `lower`, reporting the caps whether or not it refuses.
///
/// `caps` is written at the check point and is `None` only where the lowering never reached it --
/// a refusal from the record loop or earlier (a sweep past 253 bytes, a merged program past 4000
/// frames, a rule conflict). Those are refusals about one object, which name it themselves; the
/// capacity refusals are about the whole song, and are the ones a report has to survive.
///
/// The commands the song plays: the command lane over exactly the pieces the entry lists are cut
/// from (`Song::segments`: each clip's window, less what a clip on top covers). Every pre-scan
/// that decides something song-wide from "does the song place command X" reads this and never
/// `song.cmds`, which is the stored patterns -- unarranged clips and the steps outside a clip's
/// window included. Read whole, a FILTER command in a clip nothing plays would zero the song's
/// filter routing, a VIBSET would bind SidFactory2's vibrato rule, a TEMPO would refuse
/// GLIDE_FUSED and grow the swing tables, and a re-point would lower a program (or refuse the
/// export) for a lane no voice reaches -- all from data a composer had set aside.
///
/// In pool order, each stored step once however many clips play it, so the swing tables they
/// fill come out in pool order.
/// How many frames an arpeggio's cursor stands on its first row when a note init (or `c_arp`
/// after one) seeds it: the init frame, then the counter's seed -- the speed + 1, as long as every
/// other row, or the speed alone under 1st Frame Arp's SidFactory2 rule (`ARP_SF2`).
fn arp_first_frames(aspd: usize, short: bool) -> u16 {
    (1 + aspd + usize::from(!short)) as u16
}

/// An arp program's readback map. One step per data byte, or the readback names no row at all:
/// `Prog::row` is `self.step(cur)?.row(k)`, so an empty `steps` would make every arp head report
/// `row = None`, and the head would publish as row 0 for every voice. The two-byte `$7f dest`
/// terminator gets no step: no frame rests on it. Offsets are relative to the entering cursor
/// `acur`, since a shared body is walked from a different start by each user that names it; the
/// first step lasts `first` frames and every later one (speed >> 4) + 1.
fn arp_prog(abase: usize, blen: usize, lo: usize, acur: usize, aspd: usize, first: u16, src: place::Src) -> place::Prog {
    let k0 = acur - abase;   // 0 unless the window's repeat precedes its start, which would leave
                             // the bytes before the cursor outside `holds_on`
    let steps = (k0..blen.saturating_sub(2))
        .map(|k| {
            let off = (abase + k - acur) as u16;
            let frames = if k == k0 { first } else { (aspd + 1) as u16 };
            place::Step { off, bytes: 1, frames, rows: vec![(lo + k) as u16], subs: vec![(off, frames)] }
        })
        .collect();
    place::Prog {
        base: acur as u16, len: (blen - k0) as u16, page: 0, src,
        term: (abase + blen - 2 - acur) as u16, steps,
    }
}

/// An arp lane's packed body, as `arp_pool` places it: the window's rows from the earlier of its
/// start and its loop, then a `$7f` marker and the loop's row relative to the body (`place`
/// patches it absolute). (body, the row the body's byte 0 stands for, the start's offset in it,
/// frames-1 a row).
fn arp_body(l: &Lane) -> Result<(Vec<u8>, usize, usize, usize), String> {
    let (st, en, rp) = (l.start as usize, l.end as usize, l.repeat as usize);
    if en >= l.data.len() || st > en || rp > en {
        return Err(format!("arp lane window {st}..{en} repeat {rp} outside {} rows", l.data.len()));
    }
    let lo = st.min(rp);
    let mut body: Vec<u8> = l.data[lo..=en].to_vec();
    if body.iter().any(|&v| v == 0x7f) {
        return Err("an arp row of $7f collides with the pool's jump marker".into());
    }
    body.push(0x7f);
    body.push((rp - lo) as u8);
    Ok((body, lo, st - lo, (l.speed >> 4) as usize))
}

fn played_cmds(song: &Song) -> Vec<[u8; 3]> {
    let mut on: Vec<Vec<bool>> = song.cmds.iter().map(|c| vec![false; c.len() / 3]).collect();
    for v in 0..3 {
        for g in song.segments(v) {
            let Some(m) = song.arrangement[v].get(g.clip).and_then(|c| on.get_mut(c.seq as usize)) else { continue };
            for x in m.iter_mut().skip(g.offset as usize).take(g.len as usize) {
                *x = true;
            }
        }
    }
    song.cmds.iter().zip(&on)
        .flat_map(|(c, m)| c.chunks_exact(3).zip(m).filter(|(_, &p)| p).map(|(k, _)| [k[0], k[1], k[2]]))
        .collect()
}

pub fn lower_caps(song: &Song, o: &Opts, caps_out: &mut Option<Caps>) -> Result<Packed, String> {
    let mut notes: Vec<String> = Vec::new();
    // ...the start point's among them, which `init` runs as a tick would (`Opts::start`)
    let mut played = played_cmds(song);
    played.extend(o.start.iter().map(|x| x.1));
    played.extend(o.start_needs.iter().filter_map(|h| match h { StartNeed::Cmd(k) => Some(*k), _ => None }));
    let family = o.family;
    let compat_on = o.compat == Compat::On || (o.compat == Compat::Auto && family == Family::Censored);
    let p = &song.params;
    let filter_law = filter_law_for(p, family);
    let arp_on = arp_lane_on(p, family);
    // 1st Frame Arp: the counter a note init gives its arpeggio's first row (`ARP_SF2`, player3.s
    // at the note init), so the readback can say how long that row stands
    let arp_short = arp_first_short(p.arp_first, family);
    let arp_sticky = p.arp_sticky != 0;
    // The ARP command: lowered only where the Arpeggio lane is on, as the lanes are, and
    // pre-scanned because it changes what the records' pass emits -- both arp columns for every
    // record (the note init reads them once ARP_TAB is bound), and the pool's first byte
    let arp_cmd_any = arp_on && (played.iter().any(|k| k[0] == crate::cmds::ARP)
        || song.automation.iter().any(|seat| seat.iter().any(|e| e[2] == crate::cmds::ARP)));
    // The SID write order: 1 delay-bug safe (Cadaver's), 2 envelope first (ADSR_SF2), 3 gate
    // first (GATE_FIRST). Under the CLI's `auto` the song's own setting wins, and 0 there is the
    // origin's default.
    let write_order: u8 = match o.adsr {
        Adsr::Cadaver => 1,
        Adsr::Sf2 => 2,
        Adsr::GateFirst => 3,
        Adsr::Song => if p.adsr_sf2 != 0 { 2 } else { 1 },
        Adsr::Auto => match p.write_order {
            1..=3 => p.write_order,
            // GoatTracker's relocator packs altplayer for a hard-restart ADSR of $F000 or more
            // (greloc.c:1526), and its normal player below that
            _ if family == Family::Gt && p.hr_adsr >= 0xf000 => 3,
            _ if matches!(family, Family::Sf2 | Family::Sw) || (family == Family::Gt && p.hr_adsr < 0xf000) => 2,
            _ => 1,
        },
    };
    let adsr_on = write_order == 2;
    let gate_first = write_order == 3;
    // the per-song settings (song.rs Params: 0 = the origin's default) bind under the CLI's `auto`
    let glide_fused = o.glide_fused || (o.glide_auto && p.glide_law == 2);
    // `auto`: the seed `cutoff_seed_for` resolves, unless the song names its own
    let cutoff_seed = cutoff_seed_for(p, family);
    let cutoff_none = o.cutoff_seed == CutoffSeed::None || (o.cutoff_seed == CutoffSeed::Auto && cutoff_seed == 4);
    let cutoff_fold = o.cutoff_seed == CutoffSeed::Fold || (o.cutoff_seed == CutoffSeed::Auto && cutoff_seed == 2);
    // the third form, SF2's frame: the song's `cutoff_seed` 3 (the SF2 importer's
    // selection) or the CLI's `hold`; nothing is published on the seize frame
    let cutoff_hold = o.cutoff_seed == CutoffSeed::Hold || (o.cutoff_seed == CutoffSeed::Auto && cutoff_seed == 3);
    let seed = if cutoff_hold { curve::Seed::Hold } else if cutoff_none { curve::Seed::None } else if cutoff_fold { curve::Seed::Fold } else { curve::Seed::Head };
    let park_stop = o.vibpark_stop;
    let owner = (p.filter_voice.max(1) - 1) as usize;
    let mut routing = p.filter & 0x0f;
    // CMD_FILTER: a song that places a filter command binds the axis; its SETF rows carry the
    // resonance nibble only and the player ORs the runtime-sticky routing in.
    let filter_cmd = played.iter().any(|k| k[0] == crate::cmds::FILTER)
        || song.automation.iter().any(|seat| seat.iter().any(|e| e[2] == crate::cmds::FILTER));
    let filter_axis = filter_cmd;
    if filter_axis {
        routing = 0;
    }

    // The 1.7 linear sweeps' generators write the slot's curve in the model
    // (`Song::sweep_generate`), so the song is lowered as it is.
    let s: &Song = song;
    let rec: &[u8] = &s.instruments;
    let lanes: &[Lane] = &s.lanes;
    let il = &s.instr_lanes;
    // FILT_LO settles the cutoff Set row's own size (`$00 v lo`), so it is decided before any program
    // is placed: Cutoff curves at 11 bits (`cutoff_bits_for`), not low rastertime, and a cutoff
    // program -- an instrument's, or one a CMD_RPT re-points -- with a fraction ($d415's bits: a Set's
    // low nibble, or a ramp's low byte). A table's Sets and a sweep's whole-step ramps carry none.
    let filt_lo = cutoff_bits_for(&s.params, family) == 11 && !o.low_raster && {
        let mut cut: BTreeSet<usize> = il.iter().map(|x| x[3] as usize).filter(|&l| l != 0).collect();
        for k in &played {
            if k[0] == crate::cmds::RPT && k[1] == 3 && k[2] != 0 {
                cut.insert(k[2] as usize);
            }
        }
        cut.iter().any(|&l| lanes.get(l).map_or(false, |l| !l.rows.is_empty() && rows_of(l).iter().any(|r| match *r {
            Row::Set(v) => v & 0x0f != 0,
            Row::Ramp { d, n } => n > 0 && d & 0xff != 0,
        })))
    };

    // ---- arrangement -> per-voice entry lists
    let mut entries: [Vec<Entry>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut allsegs: [Vec<(i64, u8, u8, i64, i64, usize)>; 3] = Default::default();
    // Overlapping clips resolve topmost-wins, non-destructively: `Song::segments` paints the
    // voice top-down, so a covered clip plays only the parts no higher clip covers, each piece a
    // window (offset, length) into its own pattern. A voice with no overlap paints one piece per
    // clip, exactly its window.
    for v in 0..3 {
        let mut segs = Vec::new();
        for g in s.segments(v) {
            let c = &s.arrangement[v][g.clip];
            segs.push((g.start as i64, c.transpose, c.seq, g.offset as i64, g.len as i64, g.clip));
        }
        segs.sort();
        allsegs[v] = segs;
    }
    let mut loop_entry = [0usize; 3];
    let mut loop_set = [false; 3];
    // Every voice plays to one end and goes back to one loop point, together -- the loop's where
    // the export takes them (`Opts::song_loop`), else under Last clip wins or with the loop on the
    // song's top and its last clip's end. Otherwise each voice wraps at its own end, back to its own
    // `tunerestart`th clip in time (`Song::loop_clip`).
    let together = o.song_loop.or_else(|| s.voices_together().then(|| (0, s.clips_end())));
    let back = together.map(|(r, _)| r as i64);
    // Empty steps over [from, to), in rests of at most 255 steps (a sequence's step count is a
    // byte), one beginning on the loop point where it falls inside.
    let rests = |out: &mut Vec<Entry>, from: i64, to: i64| {
        let mut t = from;
        while t < to {
            let stop = match back { Some(c) if t < c && c < to => c, _ => to };
            let ch = (stop - t).min(255) as usize;
            out.push(Entry { tr: 0, st: vec![0u8; ch * 4], cl: vec![0u8; ch * 3], t0: t as u32, kind: Kind::Rest });
            t += ch as i64;
        }
    };
    for v in 0..3 {
        let segs = &allsegs[v];
        for w in segs.windows(2) {
            if w[0].0 + w[0].4 > w[1].0 {
                return Err(format!("overlapping clips on voice {v}"));
            }
        }
        let loop_clip = s.loop_clip(v);
        let mut cursor: i64 = 0;
        for &(start, tr, seq, off, pl, idx) in segs {
            // A gap between clips is empty steps, as the space between two notes inside a clip is:
            // the notes say where they end, and a clip is a container of data, not of music. A
            // gate-off here would release a note held into the gap.
            if start > cursor {
                rests(&mut entries[v], cursor, start);
            }
            let pool = &s.pool[seq as usize];
            let a = (off * 4).max(0) as usize;
            let b = ((off + pl) * 4).max(0) as usize;
            let st: Vec<u8> = pool.get(a.min(pool.len())..b.min(pool.len())).unwrap_or(&[]).to_vec();
            let mut cl: Vec<u8> = match s.cmds.get(seq as usize) {
                Some(c) => {
                    let (ca, cb) = ((off * 3).max(0) as usize, ((off + pl) * 3).max(0) as usize);
                    c.get(ca.min(c.len())..cb.min(c.len())).unwrap_or(&[]).to_vec()
                }
                None => vec![],
            };
            let want = (pl * 3).max(0) as usize;
            if cl.len() < want {
                cl.resize(want, 0);
            }
            if Some(idx) == loop_clip && !loop_set[v] {
                loop_entry[v] = entries[v].len();
                loop_set[v] = true;
            }
            entries[v].push(Entry { tr, st, cl, t0: start as u32, kind: Kind::Clip });
            cursor = start + pl;
        }
        if let Some((r, end)) = together.filter(|_| !segs.is_empty()) {
            // ...a voice out of clips playing empty steps to the end, as a gap between clips does
            if cursor > end as i64 {
                return Err(format!("voice {v} plays on to tick {cursor}, past the song's end at tick {end}"));
            }
            rests(&mut entries[v], cursor, end as i64);
            loop_entry[v] = entries[v].iter().position(|e| e.t0 == r)
                .ok_or_else(|| format!("voice {v} has no orderlist entry beginning on the locator loop point, tick {r}: a clip crosses it"))?;
        }
        if entries[v].is_empty() {
            entries[v].push(Entry { tr: 0, st: vec![0x60, 0, 0, 0], cl: vec![0, 0, 0], t0: 0, kind: Kind::Rest });
        }
    }

    // ---- NST: each step's on the voice's lane and then the clip's, as one change to the voice's switches.
    // A prefix and not a command row, so from here on none is among a step's commands.
    let mut nst_at: BTreeMap<(usize, u32), nst::Op> = BTreeMap::new();
    // (the global lane plays on voice 1, first)
    for (seat, v) in [(3, 0), (0, 0), (1, 1), (2, 2)] {
        for e in s.automation[seat].iter().filter(|e| e[2] == crate::cmds::NST) {
            let at = nst_at.entry((v, e[0] as u32 | ((e[1] as u32) << 8))).or_default();
            *at = at.then(nst::Op::of(e[3], e[4]));
        }
    }
    for v in 0..3 {
        for e in entries[v].iter_mut() {
            for (i, k) in e.cl.chunks_exact_mut(3).enumerate().filter(|(_, k)| k[0] == crate::cmds::NST) {
                let at = nst_at.entry((v, e.t0 + i as u32)).or_default();
                *at = at.then(nst::Op::of(k[1], k[2]));
                k.fill(0);
            }
        }
        let end = entries[v].last().map_or(0, |e| e.t0 + (e.st.len() / 4) as u32);
        nst_at.retain(|at, _| at.0 != v || at.1 < end);
    }

    // ---- the clip-boundary stagger option: where all three voices resolve a sequence boundary
    // on one tick while three notes init, carry the next entry's first event into the outgoing
    // entry on one voice.
    let mut clip_moves: Vec<(u32, usize, u32)> = Vec::new();
    if o.clipstagger {
        let first_event = |st: &[u8], cl: &[u8]| -> (Option<usize>, usize) {
            let n = st.len() / 4;
            let starts: Vec<usize> = (0..n).filter(|&j| st[4 * j] != 0 || cl[3 * j] != 0).collect();
            match starts.len() {
                0 => (None, n),
                1 => (Some(starts[0]), n),
                _ => (Some(starts[0]), starts[1]),
            }
        };
        let boundary = |e: &Entry| -> (u32, bool) {
            let n = e.st.len() / 4;
            let mut last = 0;
            for j in 0..n {
                if e.st[4 * j] != 0 || e.cl[3 * j] != 0 {
                    last = j;
                }
            }
            (e.t0 + last as u32, is_note(e.st[4 * last]))
        };
        let mut bt: [BTreeMap<u32, usize>; 3] = Default::default();
        for v in 0..3 {
            for (n, e) in entries[v].iter().enumerate() {
                let (t, isnote) = boundary(e);
                if isnote {
                    bt[v].insert(t, n);
                }
            }
        }
        let ticks: Vec<u32> = bt[0].keys().filter(|t| bt[1].contains_key(t) && bt[2].contains_key(t)).copied().collect();
        for t in ticks {
            for v in 0..3 {
                let n = bt[v][&t];
                if n + 1 >= entries[v].len() || n + 1 == loop_entry[v] {
                    continue;
                }
                let (e1, e2) = (entries[v][n].clone(), entries[v][n + 1].clone());
                let (j0, k) = first_event(&e2.st, &e2.cl);
                let Some(j0) = j0 else { continue };
                if k >= e2.st.len() / 4 {
                    continue;   // nothing to carry, or it would empty the entry
                }
                let pitched = is_note(e2.st[4 * j0]);
                if pitched && (e1.tr != e2.tr || e1.kind != e2.kind || opts_out(&e1.st) != opts_out(&e2.st)) {
                    continue;
                }
                let mut st = e1.st.clone();
                st.extend_from_slice(&e2.st[..4 * k]);
                let mut cl = e1.cl.clone();
                cl.extend_from_slice(&e2.cl[..3 * k]);
                entries[v][n] = Entry { tr: e1.tr, st, cl, t0: e1.t0, kind: e1.kind };
                entries[v][n + 1] = Entry { tr: e2.tr, st: e2.st[4 * k..].to_vec(), cl: e2.cl[3 * k..].to_vec(), t0: e2.t0 + k as u32, kind: e2.kind };
                clip_moves.push((t, v, e2.t0 + j0 as u32));
                break;
            }
        }
        for &(t, v, t2) in &clip_moves {
            notes.push(format!("clip-boundary stagger: voice {v}'s boundary at tick {t} moved to tick {t2} (its next sequence's first event carried over)"));
        }
    }

    // ---- used instruments, and which voices play them
    let mut used: BTreeSet<u8> = BTreeSet::new();
    let mut voice_of: BTreeMap<u8, BTreeSet<usize>> = BTreeMap::new();
    // GOC_INSTR_BY_USE=1: instrument changes per placement -- how often each prefix is
    // emitted, weighted by how often the clip plays -- so the busiest take the one-byte $a0-$af form
    let mut ins_changes: BTreeMap<u8, usize> = BTreeMap::new();
    for v in 0..3 {
        for e in &entries[v] {
            let mut last: Option<u8> = None;
            for k in 0..e.st.len() / 4 {
                if is_note(e.st[4 * k]) {
                    let ins = e.st[4 * k + 2];
                    used.insert(ins);
                    voice_of.entry(ins).or_default().insert(v);
                    if last != Some(ins) {
                        *ins_changes.entry(ins).or_insert(0) += 1;
                        last = Some(ins);
                    }
                }
            }
        }
    }
    let placed: Vec<u8> = used.iter().copied().collect();
    // The switches the song sets to what some instrument it plays has not got itself: the rest change
    // nothing, and go.
    let nst = {
        let own: Vec<(bool, bool)> = placed.iter().map(|&i| rec[i as usize * 19 + 15])
            .map(|f| (p.hard_restart && f & 0x40 == 0, f & crate::song::INSTR_NO_GOFF == 0)).collect();
        let (hr, goff) = (|want: bool| own.iter().all(|o| o.0 == want), |want: bool| own.iter().all(|o| o.1 == want));
        let idle = [(hr(true) || !p.hard_restart, nst::HR_ON), (hr(false), nst::HR_OFF), (goff(true), nst::GOFF_ON), (goff(false), nst::GOFF_OFF)]
            .iter().filter(|x| x.0).fold(0, |m, x| m | x.1);
        nst::Nst::new(nst_at.values().copied(), o.switched, idle)
    };
    nst_at.retain(|_, op| nst.changes(*op));
    // An auditioned instrument is cut as if a note played it, on any voice, since a live note
    // may land on any; and one an export's start is on, as if a note before it did.
    for i in o.audition.iter().copied().chain(o.start_needs.iter().filter_map(|h| match h { StartNeed::Instr(i) => Some(*i), _ => None })) {
        if used.insert(i) {
            voice_of.entry(i).or_default().extend(0..3);
        }
    }
    // The 1.7 sweeps on the instruments a note names. Each sweep the record plays is a curve its
    // generator wrote (`Song::promote_sweeps` at load), so a sweep with no armed curve behind it is
    // one that never generated -- bytes a song built in code wrote straight into the record, or a
    // curve too long to hold -- and a pulse curve written for the other seed binding is a frame's
    // worth of program out.
    {
        use crate::song::{SWEEP_GEN, SWEEP_LATCH, SWEEP_SEEDFOLD};
        for &u in &used {
            let (i, b) = (u as usize, u as usize * 19);
            let g = s.instr_sweepgen[i];
            if rec[b + 6..b + 10].iter().any(|&x| x != 0) {
                return Err(format!("instrument {i:02X} has 1.7 pulse sweep bytes (6-9) in its record: the 12-bit `instr_pw12` is their only store, which `Song::from_save` derives"));
            }
            if rec[b + 14] != 0 || rec[b + 10] & 1 != 0 {
                return Err(format!("instrument {i:02X} has 1.7 cutoff sweep bytes in its record: they are the generator's knobs (`instr_sweepgen`), which `Song::from_save` moves"));
            }
            // an all-zero record never swept (`promote_sweeps` skips it too), whatever
            // `instr_pw12` holds -- a slot a clip names before anything was authored in it
            let blank = rec[b..b + 19].iter().all(|&x| x == 0);
            if !blank && rec[b + 15] & 0x10 == 0 && s.instr_pw12[i][2] & 0xfff != 0 {
                return Err(format!("instrument {i:02X}'s pulse sweep has no curve behind it: {}", if g[0] & SWEEP_GEN != 0 {
                    "it generates one too long to hold" } else { "a 1.7 sweep `Song::from_save` never promoted" }));
            }
            if g[4] & SWEEP_GEN != 0 && rec[b + 15] & 0x20 == 0 && (g[3] != 0 || g[4] & SWEEP_LATCH != 0) {
                return Err(format!("instrument {i:02X}'s cutoff sweep has no curve behind it: it generates one too long to hold"));
            }
            let generated = g[0] & SWEEP_GEN != 0 && rec[b + 15] & 0x10 != 0
                && lanes.get(il[i][2] as usize).map_or(false, |l| !l.rows.is_empty());
            let runs_on = family.width_runs_on();
            if generated && (g[0] & SWEEP_SEEDFOLD == 0) != runs_on {
                return Err(format!("instrument {i:02X}: its pulse sweep was generated for {} seed, and this song's origin plays {} -- turn a sweep knob to regenerate it",
                                   if runs_on { "a folded" } else { "an unfolded" }, if runs_on { "none" } else { "one" }));
            }
        }
    }
    let lacc_on_of = |i: u8| -> bool { rec[i as usize * 19 + 3] & 1 != 0 };
    // The switch binds WAVE_ACC only where it moves a walk. A program it is off on that moves as
    // well keeps reading its rows as offsets from the note (WAVE_ACC_ROW), since an arpeggio plays on
    // a `$80` row and a tie replaces `v_note` between two rows, and rows written as changes break both.
    let mut accumulating: BTreeSet<u8> = BTreeSet::new();
    let mut plain_moves = false;
    for &i in &used {
        let pitch = il[i as usize][0];
        if wave::accumulation_moves(if pitch != 0 { lanes.get(pitch as usize) } else { None })? {
            if lacc_on_of(i) {
                plain_moves = true;
            } else {
                accumulating.insert(i);
            }
        }
    }
    let wave_acc = !accumulating.is_empty();
    let acc_row = wave_acc && plain_moves;

    // ---- automation seats -> per-voice, per-tick command lists (the CMD2 chain)
    let mut stepcmd: [HashSet<u32>; 3] = Default::default();
    for v in 0..3 {
        for e in &entries[v] {
            for i in 0..e.st.len() / 4 {
                if e.cl[3 * i] != 0 {
                    stepcmd[v].insert(e.t0 + i as u32);
                }
            }
        }
    }
    let mut autotick: [HashMap<u32, Vec<(u8, u8, u8)>>; 3] = Default::default();
    for seat in 0..3 {
        for e in s.automation[seat].iter().filter(|e| e[2] != crate::cmds::NST) {
            let t = e[0] as u32 | ((e[1] as u32) << 8);
            autotick[seat].entry(t).or_default().push((e[2], e[3], e[4]));
        }
    }
    let depth = |autotick: &[HashMap<u32, Vec<(u8, u8, u8)>>; 3], stepcmd: &[HashSet<u32>; 3], v: usize, t: u32| -> usize {
        autotick[v].get(&t).map_or(0, |x| x.len()) + if stepcmd[v].contains(&t) { 1 } else { 0 }
    };
    let mut rerouted = 0usize;
    for e in s.automation[3].iter().filter(|e| e[2] != crate::cmds::NST) {
        let t = e[0] as u32 | ((e[1] as u32) << 8);
        let ev = (e[2], e[3], e[4]);
        let mut v = 0usize;
        if depth(&autotick, &stepcmd, 0, t) >= 2 {
            // a voice's own command cannot move to another voice
            if !crate::cmds::global_lane(ev.0) {
                return Err(format!("the global automation lane's {} at tick {t} plays on voice 1, which already has two commands \
                                    there, and a voice plays two a tick at most: move one of the three to another tick.",
                                   crate::cmds::name(ev.0)));
            }
            let cands: Vec<usize> = (0..3).filter(|&u| depth(&autotick, &stepcmd, u, t) < 2).collect();
            if cands.is_empty() {
                return Err(format!("the global automation lane's {} at tick {t} has no voice to play on: a voice plays two commands \
                                    a tick at most, and every voice already has two there. Move it, or one of theirs, to another tick.",
                                   crate::cmds::name(ev.0)));
            }
            v = *cands.iter().min_by_key(|&&u| (depth(&autotick, &stepcmd, u, t), u)).unwrap();
            rerouted += 1;
        }
        autotick[v].entry(t).or_default().insert(0, ev);   // the global fires first
    }
    let crowded = (0..3).flat_map(|v| autotick[v].iter().map(move |(&t, evs)| (t, v, evs.len())))
        .map(|(t, v, n)| (t, v, n + if stepcmd[v].contains(&t) { 1 } else { 0 }))
        .filter(|&(_, _, n)| n > 2)
        .min();
    if let Some((t, v, n)) = crowded {
        return Err(format!("voice {} has {n} commands at tick {t}, and a voice plays two a tick at most: move one to another tick.", v + 1));
    }

    // ---- CUT_START (`Params::cut_start`, under the head and fold seeds): a CUTOFF on the tick of a
    // note that restarts the cutoff program is that note's Start, and the program's jumps move with
    // it -- its first jump included, which is what lands the command. The move has
    // to come after the restart, which clears it, so a command on a voice the frame runs earlier
    // rides on the restarting voice's event instead. `cut_at` is every (voice, tick) whose CUTOFF
    // becomes c_cutstart, with the restarting instrument's Start; `cut_drop` a clip lane's CUTOFF
    // that moved off its voice. `cut_q` is the value a CUTOFF plays at (`Opts::cut_step`).
    let filter_any = filter_law == 2 || filter_law == 3;
    // The order a frame runs the voices in (`VOICES_DOWN`)
    let voices_down = family == Family::Sw;
    let order = if voices_down { [2, 1, 0] } else { [0, 1, 2] };
    let after = |v: usize, rv: usize| if voices_down { v <= rv } else { v >= rv };
    let cut_q = |v: u8| if o.cut_step > 1 { (((v as u32) + o.cut_step / 2) / o.cut_step * o.cut_step).min(255) as u8 } else { v };
    let mut cut_at: HashMap<(usize, u32), u8> = HashMap::new();
    let mut cut_drop: HashSet<(usize, u32)> = HashSet::new();
    let mut cut_wraps: Vec<CutWrap> = Vec::new();
    if p.cut_start != 0 && matches!(seed, curve::Seed::Head | curve::Seed::Fold) {
        let armed = |ins: u8| il.get(ins as usize).is_some_and(|x| x[3] != 0)
            && rec.get(ins as usize * 19 + 15).is_some_and(|&f| f & 0x20 != 0);
        // the frame's last restart at each tick, and its instrument
        let mut last: HashMap<u32, (usize, u8)> = HashMap::new();
        let mut clip_cut: Vec<(usize, u32, u8)> = Vec::new();
        for v in order {
            let mut switched = o.switched[v];
            for e in &entries[v] {
                for i in 0..e.st.len() / 4 {
                    let (nt, fl, ins) = (e.st[4 * i], e.st[4 * i + 1], e.st[4 * i + 2]);
                    let t = e.t0 + i as u32;
                    switched = nst_at.get(&(v, t)).map_or(switched, |op| op.on(switched));
                    if is_note(nt) && fl & 0x90 == 0 && switched & nst::CUTOFF == 0 && armed(ins) && (filter_any || v == owner) {
                        last.insert(t, (v, ins));
                    }
                    if e.cl[3 * i] == crate::cmds::CUTOFF {
                        clip_cut.push((v, t, e.cl[3 * i + 1]));
                    }
                }
            }
        }
        let mut stuck = 0usize;
        let mut cuts: Vec<(usize, u32, u8)> = Vec::new();   // (voice it runs on, tick, value)
        for (v, t, val) in clip_cut {
            let Some(&(rv, _)) = last.get(&t) else { continue };
            if after(v, rv) {
                cuts.push((v, t, val));
            } else if depth(&autotick, &stepcmd, rv, t) < 2 {
                autotick[rv].entry(t).or_default().push((crate::cmds::CUTOFF, val, 0));
                cut_drop.insert((v, t));
                cuts.push((rv, t, val));
            } else {
                stuck += 1;
            }
        }
        for v in 0..3 {
            let ticks: Vec<u32> = autotick[v].iter().filter(|(t, evs)| last.contains_key(t) && evs.iter().any(|e| e.0 == crate::cmds::CUTOFF))
                .map(|(&t, _)| t).collect();
            for t in ticks {
                let rv = last[&t].0;
                let evs = autotick[v][&t].clone();
                for ev in evs.into_iter().filter(|e| e.0 == crate::cmds::CUTOFF) {
                    if after(v, rv) {
                        cuts.push((v, t, ev.1));
                    } else if depth(&autotick, &stepcmd, rv, t) < 2 {
                        let at = autotick[v].get_mut(&t).unwrap();
                        let k = at.iter().position(|e| *e == ev).unwrap();
                        at.remove(k);
                        if at.is_empty() {
                            autotick[v].remove(&t);
                        }
                        autotick[rv].entry(t).or_default().push(ev);
                        cuts.push((rv, t, ev.1));
                    } else {
                        stuck += 1;
                    }
                }
            }
        }
        if stuck > 0 {
            notes.push(format!("{stuck} cutoff command(s) on a note that restarts the cutoff program could not move after the restart (its step already has two commands) and play as before"));
        }
        for &(v, t, val) in &cuts {
            // the program's jumps, moved by the command's distance from the Start: a jump the move
            // takes past $00 or $ff wraps, as the player's byte does, and the composer is told
            let ins = last[&t].1 as usize;
            let val = cut_q(val);
            let l = &lanes[il[ins][3] as usize];
            let mut sets: Vec<u8> = if l.rows.is_empty() {
                curve::filt_table_frames(l).map(|f| f.0).unwrap_or_default()
            } else {
                rows_of(l).iter().filter_map(|r| match *r { Row::Set(x) => Some(((x >> 4) & 0xff) as u8), _ => None }).collect()
            };
            // Folded, there is no head to measure from: the Start is a table's or an opening jump's
            // own first value, and an opening ramp's folded first step is one more jump to move.
            let mut start = rec[ins * 19 + 13];
            if seed == curve::Seed::Fold {
                match rows_of(l).first() {
                    Some(&Row::Ramp { d, .. }) => sets.insert(0, ((((start as i32) << 8) + d) >> 8) as u8),
                    _ => start = sets.first().copied().unwrap_or(start),
                }
            }
            cut_at.insert((v, t), start);
            let moved = |x: u8| x as i32 + val as i32 - start as i32;
            if let Some(&x) = sets.iter().find(|&&x| !(0..=255).contains(&moved(x))) {
                cut_wraps.push(CutWrap { voice: v as u8, tick: t, instr: ins as u8, cutoff: val, start, jump: x, lands: moved(x).rem_euclid(256) as u8 });
            }
        }
    }
    let cut_start = !cut_at.is_empty();
    let mut chained = 0usize;
    let mut glide_default: BTreeSet<u8> = BTreeSet::new();

    // ---- command folding: CMD_ADSR / AD / SR / VIBRATO on a plain note step becomes an
    // instrument variant, hottest first within the 64-record cap. A lever.
    const FOLD_OPS: [u8; 4] = [crate::cmds::ADSR, crate::cmds::VIBRATO, crate::cmds::AD, crate::cmds::SR];
    let mut fold_at: HashMap<(usize, u32), (u8, Ovr)> = HashMap::new();
    let mut fold_count: BTreeMap<(u8, Ovr), usize> = BTreeMap::new();
    if o.fold {
        for v in 0..3 {
            for e in &entries[v] {
                for i in 0..e.st.len() / 4 {
                    let (nt, fl, ins, gl) = (e.st[4 * i], e.st[4 * i + 1], e.st[4 * i + 2], e.st[4 * i + 3]);
                    if !is_note(nt) || (fl & 0x90) != 0 || gl != 0 {
                        continue;   // tie, glide or accent: no init to fold into
                    }
                    let t = e.t0 + i as u32;
                    let mut ops: Vec<(u8, u8, u8)> = autotick[v].get(&t).cloned().unwrap_or_default();
                    if e.cl[3 * i] != 0 {
                        ops.push((e.cl[3 * i], e.cl[3 * i + 1], e.cl[3 * i + 2]));
                    }
                    let mut ovr: BTreeMap<&'static str, OvrVal> = BTreeMap::new();
                    for (op, p1, p2) in ops {
                        match op {
                            crate::cmds::ADSR => {
                                ovr.insert("ad", OvrVal::Int(p1 as u32));
                                ovr.insert("sr", OvrVal::Int(p2 as u32));
                            }
                            crate::cmds::AD => {
                                ovr.insert("ad", OvrVal::Int(p1 as u32));
                            }
                            crate::cmds::SR => {
                                ovr.insert("sr", OvrVal::Int(p1 as u32));
                            }
                            crate::cmds::VIBRATO => {
                                ovr.insert("vib", OvrVal::Pair(p1 as u32, p2 as u32));
                            }
                            _ => {}
                        }
                    }
                    if !ovr.is_empty() {
                        let key: (u8, Ovr) = (ins, ovr.into_iter().collect());
                        fold_at.insert((v, t), key.clone());
                        *fold_count.entry(key).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    let mut variant: BTreeMap<(u8, usize), RecKey> = BTreeMap::new();
    for &i in &used {
        for &v in &voice_of[&i] {
            variant.insert((i, v), RecKey { ins: i, keep_f: true, gv: 0, ovr: None });
        }
    }
    let mut recs: Vec<RecKey> = variant.values().cloned().collect::<BTreeSet<_>>().into_iter().collect();
    let filter_variants = recs.iter().filter(|k| !k.keep_f && il[k.ins as usize][3] != 0).count();
    let mut fold_key: HashMap<(usize, u32), RecKey> = HashMap::new();
    let mut fold_left = 0usize;
    let mut by_heat: Vec<(&(u8, Ovr), &usize)> = fold_count.iter().collect();
    by_heat.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (key, &n) in by_heat {
        if recs.len() >= 64 {
            fold_left += n;
            continue;
        }
        let Some(base_key) = variant.iter().find(|((i, _), _)| *i == key.0).map(|(_, k)| k.clone()) else { continue };
        let vkey = RecKey { ovr: Some(key.1.clone()), ..base_key };
        recs.push(vkey.clone());
        for (at, k) in &fold_at {
            if k == key {
                fold_key.insert(*at, vkey.clone());
            }
        }
    }
    recs.sort();
    let fold_variants = recs.iter().filter(|k| k.ovr.is_some()).count();
    let fold_notes = fold_key.len();

    // ---- per-record columns
    let (mut wt_l, mut wt_r): (Vec<u8>, Vec<u16>) = (Vec::new(), Vec::new());
    let mut wt_seen: HashMap<Vec<wave::WRow>, usize> = HashMap::new();
    // WAVE_ACC_ROW: the accumulating programs, laid out after every other one
    let (mut at_l, mut at_r): (Vec<u8>, Vec<u16>) = (Vec::new(), Vec::new());
    let mut at_seen: HashMap<Vec<wave::WRow>, usize> = HashMap::new();
    let mut wave_base: HashMap<u16, usize> = HashMap::new();   // re-point: the wave lane -> its merged base row
    let mut wave_ins: HashMap<u16, usize> = HashMap::new();    // ...and the instrument whose record placed it there
    let mut rp_base: HashMap<u16, usize> = HashMap::new();     // ...as a re-point enters it: packed against its own first cell
    let (mut pulse_pool, mut vib_pool, mut filt_pool) = (Pool::new("pulse"), Pool::new("vib"), Pool::new("filt"));
    let mut arp_pool = Pool::new("arp");   // ARP_TAB: the second pitch program, slot ARP_SLOT
    if arp_cmd_any {
        // c_arpm points at the row BEFORE a program's first, so no program may begin at row 1
        // (cursor 0 parks the walker): a jump marker there, which begins no program
        arp_pool.place(&[0x7f], None);
    }
    let mut vib_pool2 = Pool::new("vib2");   // the vibrato pool's second page: fused curves only (GLIDE_FUSED2)
    let mut filt_pool2 = Pool::new("filt2"); // the cutoff pool's second page (FILT_PAGES, ins_fpg)
    let mut places: Vec<place::RecPlace> = Vec::new();   // the host's placement map
    let mut cmd_wave: Vec<place::WaveProg> = Vec::new();
    let mut cmd_curve: Vec<(place::Kind, place::Prog)> = Vec::new();
    let mut fpgs: Vec<u8> = Vec::new();      // per record, the cutoff program's page
    // per record, the arp program's base cursor and its frames-1 a row (ARP_TAB). Side vectors
    // because the columns are Options: they reach `Cols` below only if some record has one.
    let (mut arp_cur, mut arp_spd): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    let mut cols = Cols::default();
    let (mut clamped, mut wave_fold, mut unrolled) = (0usize, 0usize, 0usize);
    // The table this song ships and the fixed-row ceiling that comes with it -- one call, because
    // the two are one decision (`freq_table_for`). Every origin with a top shares one; the SF2
    // table has none, and that is a property of the table rather than an exception beside it.
    let (freq_lo, freq_hi, note_top) = freq_table_for(p);
    let (mut pulse_prepend, mut pulse_synth, mut pulse_hold) = (0usize, 0usize, 0usize);
    let mut pulse_none = 0usize;   // GT records with no seed and no program (the width persists)
    let mut gen_vib = 0usize;
    let mut vdepths: Vec<u8> = Vec::new();   // the Vibrato's depth byte per record (ins_vdepth)
    // ---- the speed table (GT 3.7): (L, R) pairs interned 1-based -- an 8-bit glide rate is
    // (0, rate); a song's own `speeds` entry is taken as it is. A Vibrato entry is not interned:
    // the record and the command carry its values themselves
    let mut spd_l: Vec<u8> = Vec::new();
    let mut spd_r: Vec<u8> = Vec::new();
    let mut spd_at: HashMap<(u8, u8), usize> = HashMap::new();
    // A bend line's target frequency, interned apart from the rates: CALCSPEED is bit 7 of a rate's
    // first byte, which a target of $8000 or more would set for no rate at all
    let mut tgt_at: HashMap<(u8, u8), usize> = HashMap::new();
    // CMD_BENDP's records (step, K, end), interned 1-based the same way, and CMD_BENDL's
    let mut bnp: Vec<[u16; 3]> = Vec::new();
    let mut bnp_at: HashMap<[u16; 3], usize> = HashMap::new();
    let mut bnl: Vec<[u32; 3]> = Vec::new();
    let mut bnl_at: HashMap<[u32; 3], usize> = HashMap::new();
    let spd_index = |spd_l: &mut Vec<u8>, spd_r: &mut Vec<u8>, spd_at: &mut HashMap<(u8, u8), usize>, pair: (u8, u8)| -> usize {
        if let Some(&i) = spd_at.get(&pair) {
            return i;
        }
        spd_l.push(pair.0);
        spd_r.push(pair.1);
        spd_at.insert(pair, spd_l.len());
        spd_l.len()
    };
    let speed_entry = |k: u8| -> Result<(u8, u8), String> {
        // The table is 1-based -- `spd_index` hands back `len()` -- so 0 names nothing and is a
        // refusal, not an index of -1. Written `k as usize - 1` it would underflow and panic the
        // editor, and a drag across the field reaches 0 on its way to any other value.
        let e = k.checked_sub(1).and_then(|i| s.speeds.get(i as usize)).ok_or_else(|| match s.speeds.len() {
            0 => format!("refers to speed-table entry {k}, and the song's speed table is empty: add one with + entry in an \
                          instrument's Speed table panel."),
            n => format!("refers to speed-table entry {k}, and the song's speed table holds {n}: point it at one of those."),
        })?;
        Ok((e[0], e[1]))
    };
    let lane_at = |slot: u16| -> Option<&Lane> { if slot != 0 { lanes.get(slot as usize) } else { None } };
    // VIB_SF2 is the song's rule, not one instrument's. SF2's T1 on a row without a note arrives
    // as a Vibrato command (VIBSET), so a song whose only vibrato is a command binds the rule too
    // -- pre-scanned here because the command rows are lowered after the records. The
    // same scan says whether the song has a commanded Vibrato at all, which is what puts the
    // `ins_vdepth` column beside records that carry none (c_vibset writes the voice's copy of it).
    let vib_cmd_any = played.iter().any(|k| k[0] == crate::cmds::VIBSET)
        || s.automation.iter().any(|seat| seat.iter().any(|e| e[2] == crate::cmds::VIBSET))
        || o.live_vib.is_some();
    let mut vib_sf2 = family == Family::Sf2 && vib_cmd_any;
    // Instrument `i`'s merged wave program; `first` is 0 for a re-point, which enters mid-note.
    let wave_of = |i: usize, first: u8| -> Result<wave::PackedWave, String> {
        let (pv, pl_) = wave::pitch_values(lane_at(il[i][0]))?;
        let (wv, wl_) = wave::wave_values(lane_at(il[i][1]))?;
        let floor = wave::walk_floor(lane_at(il[i][0]))?.max(wave::walk_floor(lane_at(il[i][1]))?);
        let changes = wave_acc && (!acc_row || accumulating.contains(&(i as u8)));
        wave::pack_wave(&pv, &pl_, &wv, &wl_, lacc_on_of(i as u8), changes, 4000, note_top, first, floor)
    };
    let rpt_lanes: BTreeSet<u16> = {
        let mut want: BTreeSet<u16> = BTreeSet::new();
        for k in &played {
            if k[0] == crate::cmds::RPT && k[1] == 1 && k[2] != 0 { want.insert(k[2] as u16); }
        }
        for seat in &s.automation {
            for e in seat {
                if e[2] == crate::cmds::RPT && e[3] == 1 && e[4] != 0 { want.insert(e[4] as u16); }
            }
        }
        want
    };
    // WAVE_ACC_ROW: the accumulating programs' rows start where the others end, records' and
    // re-points' programs alike, so the others are counted first as the two loops below lay them out.
    let plain_len = if acc_row {
        let (mut seen, mut owner, mut n) = (HashSet::new(), HashMap::new(), 0usize);
        for key in &recs {
            let i = key.ins as usize;
            owner.entry(il[i][1]).or_insert(i);
            if !accumulating.contains(&key.ins) {
                let pw = wave_of(i, wave::first_for(lane_at(il[i][1]), s.instr_fw[i]))?;
                if seen.insert(pw.rows.clone()) {
                    n += pw.rows.len();
                }
            }
        }
        for lane in &rpt_lanes {
            let Some(di) = owner.get(lane).copied().or_else(|| il.iter().position(|r| r[1] == *lane)) else { continue };
            if !accumulating.contains(&(di as u8)) {
                let pw = wave_of(di, 0)?;
                if seen.insert(pw.rows.clone()) {
                    n += pw.rows.len();
                }
            }
        }
        n
    } else {
        0
    };
    for key in &recs {
        let i = key.ins as usize;
        let keep_f = key.keep_f;
        let ovr: BTreeMap<&str, OvrVal> = key.ovr.iter().flatten().map(|(k, v)| (*k, v.clone())).collect();
        let b = i * 19;
        let pw = wave_of(i, wave::first_for(lane_at(il[i][1]), s.instr_fw[i]))?;
        clamped += pw.clamped;
        wave_fold += pw.folded;
        unrolled += pw.unrolled;
        let base = if acc_row && accumulating.contains(&key.ins) {
            wave_place(&pw.rows, &mut at_l, &mut at_r, &mut at_seen, plain_len)
        } else {
            wave_place(&pw.rows, &mut wt_l, &mut wt_r, &mut wt_seen, 0)
        };
        wave_base.entry(il[i][1]).or_insert(base);
        wave_ins.entry(il[i][1]).or_insert(i);
        // pulse program
        let mut pcur = 0usize;
        let mut pplace = Placed::default();
        let mut pulse_src = place::Src::Packer;
        let armed_p = il[i][2] != 0 && (rec[b + 15] & 0x10) != 0;
        let plane = lane_at(il[i][2]);
        if armed_p && plane.map_or(false, |l| !l.rows.is_empty()) {
            let l = plane.unwrap();
            pulse_src = place::Src::Lane(il[i][2]);
            let mut rws = rows_of(l);
            let mut rpt = l.repeat as usize;
            // A GT or SID-Wizard import's Ramp-first program continues from the voice's width, as those
            // trackers' pulse tables do (the width persists): no Set prepended, no seed folded -- either
            // would restart the width at every note and cost the ramp its first frame.
            // Per emitted row, the authored row it came from -- 1:1 until the seed moves it
            let mut src: Vec<usize> = (0..rws.len()).collect();
            // A generated sweep's seed is already folded into its first step (`Song::sweep_generate`),
            // so it opens with a Set and reaches neither branch below.
            if matches!(rws[0], Row::Ramp { .. }) && !family.width_runs_on() {
                let pw = s.instr_pw12[i][3] as u32 & 0xfff;
                if o.pw_seed {
                    let mut r2 = vec![Row::Set(pw)];
                    r2.extend_from_slice(&rws);
                    rws = r2;
                    rpt += 1;
                    src.insert(0, usize::MAX);   // the prepended Set is the packer's, not a row
                    pulse_prepend += 1;
                }
            }
            let (mut body, offs, kind, subs) = encode_curve(&rws, rpt, true)?;
            let term = body.len();
            pcur = match kind {
                LoopKind::Jump(dest) => {
                    body.push(0x7f);
                    body.push(dest as u8);
                    let p = body.len() - 1;
                    pulse_pool.place(&body, Some(p))
                }
                LoopKind::Stop => {
                    body.push(0xff);
                    pulse_pool.place(&body, None)
                }
            };
            pplace = Placed {
                cur: pcur, base: pcur, len: body.len(), page: 0, term, offs,
                row_of: src.iter().map(|&r| if r == usize::MAX { None } else { Some(r as u16) }).collect(),
                subs,
                ..Placed::default()
            };
        } else if armed_p && plane.map_or(false, |l| !l.data.is_empty()) {
            return Err(format!("instrument {i:02X} has a pulse TABLE lane"));
        }
        // no program and no width of its own, where the width runs on from note to note
        let unset = family.width_runs_on() && s.instr_pw12[i][3] & 0xfff == 0;
        if pcur == 0 && unset && family == Family::Gt {
            // a GT import writes no pulse seed -- PV0 0 under GoatTracker's rules is "not
            // authored", the instrument gets no pulse program at all and the width persists
            // across its notes, which is GoatTracker's rule and what its own export shows.
            pulse_none += 1;
        } else if pcur == 0 {
            // a synthetic one-row pulse Set for an authored PV0 with no pulse lane
            // (PV0 = 0 is an authored width and gets a program too).
            let pw = s.instr_pw12[i][3] as u32 & 0xfff;
            // SID-Wizard leaves the width too, but stops the program the voice was on as the instrument is
            // selected (player.asm TABLRST): one that holds.
            let (mut body, _, _, _) = if o.pw_seed && !unset {
                pulse_synth += 1;
                encode_curve(&[Row::Set(pw)], 0, true)?
            } else {
                pulse_hold += 1;
                encode_curve(&[Row::Ramp { d: 0, n: 1 }], 0, true)?
            };
            let term = body.len();
            body.push(0xff);
            pcur = pulse_pool.place(&body, None);
            // the packer's own one-row program: no lane authored it, so `row_of` is None and a
            // cursor inside it resolves to a program and to no row, which is the truth
            pplace = Placed { cur: pcur, base: pcur, len: body.len(), page: 0, term,
                              offs: vec![0], row_of: vec![None], ..Placed::default() };
        }
        // Vibrato: the instrument's curve. The generator's knobs write that curve in the editor
        // (`Song::vib_generate`: the Vibrato's knobs and a ramp) and the packer plays what the
        // lane holds, so a composer's edit and the generator's output are one program with one
        // producer.
        let (mut fx, mut vparam) = (0u8, 0usize);
        let (mut vplace, mut fplace) = (place::Prog::default(), place::Prog::default());
        if rec[b + 16] & 0x0f != 0 {
            // `Song::promote_vib17` leaves them where the generator could not hold the curve; a
            // song built in code that writes them directly never went through it at all
            return Err(format!("instrument {i:02X} has 1.7 vibrato bytes (${:02x}, {}, {}) in its record: `Song::from_save` turns them into the instrument's vibrato curve unless it is too long to hold",
                               rec[b + 16], rec[b + 17], rec[b + 18]));
        }
        let vgen = s.instr_vibgen[i];
        if let Some(l) = lane_at(il[i][4]).filter(|l| !l.rows.is_empty()) {
            if vgen[4] & crate::song::VIBGEN_ON != 0 && vgen[1] != 0 {
                // an odd leg is another curve under the other Vibrato centring
                let centred = vib_centre_on(s.params.vib_centre, family);
                if crate::song::vibgen_stale(vgen, centred) {
                    return Err(format!("instrument {i:02X}: its vibrato was generated with Vibrato centring {}, and the song has it {} -- turn a generator knob to regenerate it",
                                       if centred { "off" } else { "on" }, if centred { "on" } else { "off" }));
                }
                gen_vib += 1;
            }
            let pl = place_vib(l, &mut vib_pool, park_stop, None)?;
            vplace = place::prog(&pl, place::Src::Lane(il[i][4]));
            vparam = pl.cur;
            fx = 5;
        }
        // The Vibrato: fx 1 -- the delay, then GoatTracker's phase machine over a step cached per
        // voice. The record carries the rate (the machine's compare value, leg - 2) in
        // ins_vparam, the depth byte in ins_vdepth and the delay with the "follows the note" flag
        // in bit 7 of ins_vdelay, straight from the song's values (`instr_vibrato`; an older
        // file's speed entry is resolved on load). fx_1 starts the triangle when its counter
        // reaches 0 where gplay.c:1020 starts at 1; SidFactory2's phase conventions are the
        // song's rule (VIB_SF2), not a machine of their own.
        let mut vdelay = 0u8;
        let mut vdepth = 0u8;
        let v = s.instr_vibrato[i];
        if v[0] != 0 {
            let (leg, follows) = (v[0] & 0x7f, v[0] & 0x80);
            vib_values_ok(leg, follows != 0, v[1], v[2]).map_err(|m| format!("instrument {i:02X}: a vibrato with {m}"))?;
            vplace = place::Prog::default();   // the Vibrato owns the slot: no program
            if v[1] == 0 {
                // depth 0 is no vibrato (a new instrument's `song::VIB_OFF`), and not the kept curve
                (fx, vparam) = (0, 0);
            } else {
                fx = 1;
                vparam = (leg - 2) as usize;
                vdepth = v[1];
                vdelay = v[2] | follows;
                if family == Family::Sf2 {
                    vib_sf2 = true;
                }
            }
        }
        vdepths.push(vdepth);
        // cutoff program
        let mut fcur = 0usize;
        let mut fpg = 0u8;
        let armed_f = il[i][3] != 0 && (rec[b + 15] & 0x20) != 0;
        if keep_f && armed_f {
            let p2 = if o.filt_pages >= 2 { Some(&mut filt_pool2) } else { None };
            // under filter rule 3 (GoatTracker's) the SETF rows carry the program's routing (Lane.routing)
            let rt = lane_routing(filter_law, family, &lanes[il[i][3] as usize], routing);
            let pl = place_filt(&lanes[il[i][3] as usize], rec[b + 13], rt, &mut filt_pool, p2, park_stop, seed, &mut notes, filt_lo)?;
            fplace = place::prog(&pl, place::Src::Lane(il[i][3]));
            (fcur, fpg) = (pl.cur, pl.page);
        }
        fpgs.push(fpg);
        if let Some(OvrVal::Pair(lane, row)) = ovr.get("vib") {
            fx = 5;
            let pl = place_vib(&lanes[*lane as usize], &mut vib_pool, park_stop, Some(*row as usize))?;
            vplace = place::prog(&pl, place::Src::Lane(*lane as u16));
            vparam = pl.cur;
        }
        let ovr_int = |k: &str, dflt: u8| -> u8 {
            match ovr.get(k) {
                Some(OvrVal::Int(x)) => *x as u8,
                _ => dflt,
            }
        };
        cols.ad.push(ovr_int("ad", rec[b + 4]));
        cols.sr.push(ovr_int("sr", rec[b + 5]));
        cols.gt.push(0);   // patched below
        cols.fx.push(fx);
        cols.vparam.push(vparam as u8);
        cols.vdelay.push(vdelay);
        cols.fw.push(if s.instr_fw[i] != 0 { s.instr_fw[i] } else { pw.firstwave });   // an authored firstwave wins
        cols.pulse.push(pcur as u8);
        cols.filt.push(fcur as u8);
        cols.wave.push(base as u8);
        // ---- ARP_TAB: the second pitch program (song::ARP_SLOT), rows then a $7f marker naming
        // the row the walk re-enters at -- the pulse pool's own convention, so the walker is the
        // one the player already has. It does not go through the merged wave table: a program on
        // its own cursor and rate merged with the wave lane's unrolls over their LCM, multiplying
        // the rows.
        // Arpeggio lane off: the lane stays in the song and none of it is packed.
        let alane = if arp_on { lane_at(il[i][crate::song::ARP_SLOT]) } else { None };
        // (pool base, body length, the authored row body byte 0 stands for)
        let mut alen: Option<(usize, usize, usize)> = None;
        let (acur, aspd) = match alane {
            Some(l) if !l.data.is_empty() => {
                let (body, lo, st0, spd) = arp_body(l)?;
                let abase = arp_pool.place(&body, Some(body.len() - 1));
                alen = Some((abase, body.len(), lo));
                (abase + st0, spd)
            }
            _ => (0, 0),
        };
        // The window this record walks: from its own start cursor to the program's terminator,
        // which is the pool's last placement when this record placed one (`place` dedups, so a
        // record sharing an earlier program gets that one's extent -- looked up, not assumed).
        let aplace = match alen {
            Some((abase, blen, lo)) => arp_prog(abase, blen, lo, acur, aspd, arp_first_frames(aspd, arp_short),
                                                place::Src::Lane(il[i][crate::song::ARP_SLOT])),
            None => place::Prog::default(),
        };
        places.push(place::RecPlace {
            instr: key.ins,
            ovr: key.ovr.clone(),
            wave: place::wave_prog(&pw.rows, base, lane_at(il[i][0]), lane_at(il[i][1]), il[i][0], il[i][1])?,
            pulse: place::prog(&pplace, pulse_src),
            vib: vplace,
            filt: fplace,
            arp: aplace,
        });
        arp_cur.push(acur as u8);
        arp_spd.push(aspd as u8);
    }

    // ---- the re-point commands: a wave program reached only by an off-note 8XY has no record
    // and so no merged rows; its (pitch, wave) pair is the variant the importer made for it
    // (instr_lanes), merged here like a record's, so CMD_RPT's wave kind finds a base row.
    // A re-point enters mid-note, so its row 1 is packed against the lane's own first cell -- the
    // hold that is the importer's "keep what is sounding" -- whatever the carrying instrument's
    // first frame: under an Own or Carry first frame a record's rows state row 1, and a re-point
    // landing there would write the importer's stand-in waveform over what GoatTracker keeps.
    // Identical rows share one base.
    for lane in rpt_lanes.iter().copied() {
        let Some(di) = wave_ins.get(&lane).copied().or_else(|| il.iter().position(|r| r[1] == lane)) else {
            return Err(format!("the RPT{} points at lane {lane}, which holds no instrument's wave program: point it at one an \
                                instrument plays.", cmd_place(s, [crate::cmds::RPT, 1, lane as u8])));
        };
        let pw = wave_of(di, 0)?;
        let base = if acc_row && accumulating.contains(&(di as u8)) {
            wave_place(&pw.rows, &mut at_l, &mut at_r, &mut at_seen, plain_len)
        } else {
            wave_place(&pw.rows, &mut wt_l, &mut wt_r, &mut wt_seen, 0)
        };
        if wave_base.get(&lane) != Some(&base) {
            cmd_wave.push(place::wave_prog(&pw.rows, base, lane_at(il[di][0]), lane_at(il[di][1]), il[di][0], lane)?);
        }
        rp_base.insert(lane, base);
    }
    if acc_row {
        if wt_l.len() != plain_len {
            return Err(format!("the wave table's programs before the accumulating ones came to {} rows, and those were \
                                placed after {plain_len}", wt_l.len()));
        }
        wt_l.append(&mut at_l);
        wt_r.append(&mut at_r);
    }

    // ---- HR class order: hard-restart records first (GT's FIRSTNOHR compare), legato records last
    // (GT's FIRSTLEGATOINSTR: no gate-off, so no hard restart whatever their own switch says). The
    // song's Hard restart off allows none: every record packs as opted out, its own switch kept for
    // when it is on.
    let legato = |k: &RecKey| -> bool { rec[k.ins as usize * 19 + 15] & crate::song::INSTR_NO_GOFF != 0 };
    let nohr = |k: &RecKey| -> bool { !p.hard_restart || rec[k.ins as usize * 19 + 15] & 0x40 != 0 || legato(k) };
    let class = |k: &RecKey| -> (bool, bool) { (nohr(k), legato(k)) };
    let mut order: Vec<usize> = (0..recs.len()).collect();
    if std::env::var("GOC_INSTR_BY_USE").as_deref() == Ok("1") {
        let uses = |k: &RecKey| std::cmp::Reverse(ins_changes.get(&k.ins).copied().unwrap_or(0));
        order.sort_by_key(|&n| (class(&recs[n]), recs[n].ins != 0, uses(&recs[n]), n));
    } else {
        order.sort_by_key(|&n| (class(&recs[n]), n));
    }
    let firstnohr = recs.iter().filter(|k| !nohr(k)).count();
    let firstlegato = recs.iter().filter(|k| !legato(k)).count();
    let mut dense: HashMap<RecKey, usize> = HashMap::new();
    let reorder = |c: &Vec<u8>| -> Vec<u8> { order.iter().map(|&old| c[old]).collect() };
    let cols2 = Cols {
        ad: reorder(&cols.ad), sr: reorder(&cols.sr), gt: reorder(&cols.gt), fx: reorder(&cols.fx),
        vparam: reorder(&cols.vparam), vdelay: reorder(&cols.vdelay), fw: reorder(&cols.fw),
        pulse: reorder(&cols.pulse), filt: reorder(&cols.filt), wave: reorder(&cols.wave), glide: None,
        fpg: if fpgs.iter().any(|&x| x != 0) || filt_pool2.len() > 0 { Some(reorder(&fpgs)) } else { None },   // the column whenever FILT_PAGES is on (a re-point may be the only page-2 user)
        // Both arp columns stand or fall together: the walker reads the speed at the cursor it
        // is stepping, so a bound `ins_arp` with no `ins_arpspd` is an undefined symbol, not a
        // slower arp.
        // A song whose only arpeggio is an ARP command's still carries both, as zeros, and so does
        // an image with the live arpeggios' regions (`Opts::live_arp`), which `c_arp1` enters at
        // their first cell: no head marker, so the arp pool and its caps stay the song's.
        arp: if arp_cur.iter().any(|&x| x != 0) || arp_cmd_any || o.live_arp { Some(reorder(&arp_cur)) } else { None },
        arpspd: if arp_cur.iter().any(|&x| x != 0) || arp_cmd_any || o.live_arp { Some(reorder(&arp_spd)) } else { None },
        // the column stands wherever FX_VIB will: an fx 1 record, or a commanded Vibrato whose
        // c_vibset writes the voice's copy (the note init reads the column for every record)
        vdepth: if cols.fx.iter().any(|&x| x == 1) || vib_cmd_any { Some(reorder(&vdepths)) } else { None },
        // the lanes' rates are bound with the multispeed's axes, below
        rc: None,
        rprof: None,
        cls: nst.forces().then(|| order.iter().map(|&n| {
            let f = rec[recs[n].ins as usize * 19 + 15];
            (if legato(&recs[n]) { nst::GOFF_OFF } else { 0 }) | if !p.hard_restart || f & 0x40 != 0 { nst::HR_OFF } else { 0 }
        }).collect()),
    };
    cols = cols2;
    places = order.iter().map(|&old| places[old].clone()).collect();
    for (new, &old) in order.iter().enumerate() {
        dense.insert(recs[old].clone(), new);
    }
    let mut records = String::from("# idx instrument nohr ad sr fold -- pack3's image record map\n");
    for (new, &old) in order.iter().enumerate() {
        let k = &recs[old];
        let fold_s = match &k.ovr {
            Some(ov) if !ov.is_empty() => ov
                .iter()
                .map(|(a, b)| {
                    let bs = match b {
                        OvrVal::Int(x) => x.to_string(),
                        OvrVal::Pair(x, y) => format!("({x},{y})"),
                    };
                    format!("{a}={bs}")
                })
                .collect::<Vec<_>>()
                .join(","),
            _ => "-".into(),
        };
        let _ = writeln!(records, "{} {} {} {} {} {}", new, k.ins, if nohr(k) { 1 } else { 0 }, cols.ad[new], cols.sr[new], fold_s);
    }

    // ---- tick lengths, swing tables
    let mut words: Vec<u16> = vec![p.swing];
    let mut speeds: Vec<u8> = vec![p.speed];
    let add_word = |words: &mut Vec<u16>, w: u16| if !words.contains(&w) { words.push(w) };
    let add_speed = |speeds: &mut Vec<u8>, sp: u8| if !speeds.contains(&sp) { speeds.push(sp) };
    for k in &played {
        if k[0] == crate::cmds::SWING {
            add_word(&mut words, k[1] as u16 | ((k[2] as u16) << 8));
        }
        if k[0] == crate::cmds::TEMPO {
            add_speed(&mut speeds, k[1]);
        }
    }
    for seat in 0..4 {
        for e in &s.automation[seat] {
            if e[2] == crate::cmds::SWING {
                add_word(&mut words, e[3] as u16 | ((e[4] as u16) << 8));
            }
            if e[2] == crate::cmds::TEMPO {
                add_speed(&mut speeds, e[3]);
            }
        }
    }
    // a static swing table per row cannot express both
    if words.len() > 1 && speeds.len() > 1 {
        return Err(tempo_and_swing(s));
    }
    let mut swing_tabs: Vec<u8> = Vec::new();
    let mut swing_at: Vec<((u8, u16), (usize, usize))> = Vec::new();
    let swing_slot = |swing_tabs: &mut Vec<u8>, swing_at: &mut Vec<((u8, u16), (usize, usize))>, speed: u8, word: u16| -> (usize, usize) {
        if let Some((_, v)) = swing_at.iter().find(|(k, _)| *k == (speed, word)) {
            return *v;
        }
        let (tab, n) = swing_table(speed, word);
        let v = (swing_tabs.len(), n);
        swing_at.push(((speed, word), v));
        swing_tabs.extend_from_slice(&tab);
        v
    };
    let (base_off, base_len) = swing_slot(&mut swing_tabs, &mut swing_at, p.speed, p.swing);
    let mut tick_lens: Vec<u32> = Vec::new();
    let mut pairs: Vec<(u8, u16)> = swing_at.iter().map(|(k, _)| *k).collect();
    for &sp in &speeds {
        for &w in &words {
            pairs.push((sp, w));
        }
    }
    for &(speed, word) in &pairs {
        let (tab, n) = swing_table(speed, word);
        tick_lens.extend(tab[..n].iter().map(|&t| t as u32 + 1));
    }
    let lmin = tick_lens.iter().copied().chain(o.shortest_tick).min().unwrap();
    // A one-frame tick has no valid gatetimer: g <= tick - 1 leaves g = 0, which is the tick frame
    // itself. Its table entry is 0.
    if let Some((sp, w, k)) = pairs.iter().find_map(|&(sp, w)| {
        let (tab, n) = swing_table(sp, w);
        tab[..n].iter().position(|&t| t == 0).map(|k| (sp, w, k))
    }) {
        return Err(short_tick(s, sp, w, k));
    }
    let g = 2u32.min(lmin - 1);
    // ---- GLIDE_FUSED: the slide lowered into the vibrato curve by fuse.rs; the refusals below
    // are its preconditions.
    let mut fuse_tick: Option<u32> = None;
    if glide_fused {
        // VIB_OFFSET + RT_SKIP 0: the compat axes
        if !compat_on {
            return Err("the fused glide rule needs the CensorEd origin: set the Origin to CensorEd, or pick another Glide rule.".into());
        }
        let is_tempo = |op: u8| op == crate::cmds::TEMPO || op == crate::cmds::SWING;
        let tempo_cmds = played.iter().filter(|k| is_tempo(k[0])).count()
            + s.automation.iter().map(|seat| seat.iter().filter(|e| is_tempo(e[2])).count()).sum::<usize>();
        let distinct: BTreeSet<u32> = tick_lens.iter().copied().collect();
        if tempo_cmds != 0 || distinct.len() != 1 {
            let lens: Vec<String> = distinct.iter().map(|n| n.to_string()).collect();
            let why = match first_place(s, |c| is_tempo(c[0])) {
                Some((at, c)) => format!("the song has a {}{at}: remove its TMP and SWG commands", crate::cmds::name(c[0])),
                None if tempo_cmds == 0 && lens.len() > 1 => format!("the song's Swing makes ticks of {} and {} frames: give the \
                                                                      Swing one step", lens[..lens.len() - 1].join(", "), lens[lens.len() - 1]),
                // one the export carries in from before its start point
                None => "the song has a TMP or SWG: remove its TMP and SWG commands".to_string(),
            };
            return Err(format!("the fused glide rule needs a tick length that never changes, and {why}, or pick another Glide rule."));
        }
        fuse_tick = Some(tick_lens[0]);
    }
    // Pulse on fetch frame and Effects on tick 0: 1 skip, 2 run, 0 the origin's default --
    // SidFactory2's driver and SID-Wizard's players run both, GoatTracker's relocator skips both
    // unless a GTUltra song turned its pulse or realtime optimization off. Low rastertime unbinds a run.
    let every_frame = matches!(family, Family::Sf2 | Family::Sw);
    let pulse_run = match p.pulse_fetch { 1 => false, 2 => true, _ => every_frame } && !o.low_raster;
    let fx_run = match p.fx_tick0 { 1 => false, 2 => true, _ => every_frame } && !o.low_raster;
    // What the window does to the voice: stopped, running, or running with the pulse held
    let window = hr_window_of(p.hr_window, family);
    let pulse_held = window == HrWindow::PulseHeld && !o.low_raster;
    let ftab_words: Vec<u32> = freq_lo.iter().zip(freq_hi.iter()).map(|(&l, &h)| ((h as u32) << 8) | l as u32).collect();
    // ---- CMD_BND: every pitch-bend line's rate and end, per placement (bend.rs). The tick lengths
    // are the song's own swing table's; a TEMPO or SWING command moves when a line arrives, never
    // where. RT_SKIP 0 (the compat axes, or effects on tick 0) runs the slide on the tick's own frame.
    if glide_fused && entries.iter().flatten().any(|e| e.cl.chunks_exact(3).any(|c| c[0] == crate::cmds::BND)) {
        return Err(format!("the fused glide rule can't play pitch bends, and the song has one{}: remove its bends, or pick another \
                            Glide rule.", first_place(s, |c| c[0] == crate::cmds::BND).map_or(String::new(), |(at, _)| at)));
    }
    let (swtab, swn) = swing_table(p.speed, p.swing);
    // FX_LATE's condition, but for the rows `bend::lower` may add: a portamento row there loses its
    // first call to the late start, where a bend line's does not.
    let late = family == Family::Sf2 && !compat_on && !o.low_raster;
    // Bend lines: 1 = straight in pitch, on every line the pitch code path can hold; Layered
    // pitch: every line rides on top, on CMD_BENDL, which has no pitch code path yet
    let (lines, bend_spans) = match &o.bend_lines {
        Some(lines) => (bend::Lines::clone(lines), Vec::new()),
        None => bend::lower(&entries, &ftab_words, note_top as usize, &|t| swtab[t as usize % swn] as u32 + 1,
                            fx_run || compat_on, late, o.bend_probe, o.bend_frames.as_deref(),
                            p.bend_rule == 1 && p.pitch_layer == 0, p.pitch_layer == 1)?,
    };
    // A stored breakpoint that starts no line comes off its step.
    for (v, es) in entries.iter_mut().enumerate() {
        for e in es {
            for i in 0..e.cl.len() / 3 {
                if e.cl[3 * i] == crate::cmds::BND && !lines.contains_key(&(v, e.t0 + i as u32)) {
                    e.cl[3 * i..3 * i + 3].fill(0);
                }
            }
        }
    }
    let rec_in_order: Vec<&RecKey> = order.iter().map(|&j| &recs[j]).collect();
    cols.gt = rec_in_order.iter().map(|k| if k.gv != 0 { (k.gv as u32).min(lmin - 1) as u8 } else { g as u8 }).collect();
    cols.gt = vec![0; cols.gt.len()];   // --gvoice: the voice default decides
    // an authored (or GT-imported) gatetimer is never overridden, clamped to the shortest tick
    // ...and SID-Wizard's is its own notes', 1 or the voice's: the column is read for the note that is coming
    let own = lead_is_the_coming_notes(family);
    for (n, k) in rec_in_order.iter().enumerate() {
        let a = s.instr_gt[k.ins as usize];
        if own {
            cols.gt[n] = (a == 1 && g >= 2) as u8;
        } else if a != 0 {
            cols.gt[n] = (a as u32).min(lmin - 1) as u8;
        }
    }
    let goff_late = own && cols.gt.contains(&1);
    // a window that parks stops nothing until it does
    let legato_stop = own && window != HrWindow::Stopped && (firstlegato < recs.len() || nst.used & nst::GOFF_OFF != 0);
    // the instrument's "routes the filter" flag (record byte 15 bit 7 = SF2's flag $20) rides in
    // bit 7 of the gatetimer column; the note init maintains the sticky routing nibble from it
    // (INS_ROUTE, the driver's $11b7-$11cc) -- no command, no step, no lag
    let mut ins_route = false;
    for (n, k) in rec_in_order.iter().enumerate() {
        if rec[k.ins as usize * 19 + 15] & 0x80 != 0 { cols.gt[n] |= 0x80; ins_route = true; }
    }
    // a record flagged INSTR_ARP_WALK (byte 15 bit 2, an SF2 T3 arpeggio) lets its pulse walk
    // through the next note's gate-off window -- driver 11's one exception to the hold ($1183 ->
    // $139c). It rides in bit 6 of the gatetimer column, set only where the code path is bound:
    // the player masks that bit only under it
    let arp_walk = pulse_held && rec_in_order.iter().any(|k| rec[k.ins as usize * 19 + 15] & 0x04 != 0);
    if arp_walk {
        for (n, k) in rec_in_order.iter().enumerate() {
            if rec[k.ins as usize * 19 + 15] & 0x04 != 0 { cols.gt[n] |= 0x40; }
        }
    }
    let g_voice: [u8; 3] = if o.gstagger { std::array::from_fn(|v| (2 + v as u32).min(lmin - 1) as u8) } else { [g as u8; 3] };
    let start_lead = o.start_lead.unwrap_or_else(|| start_lead(*g_voice.iter().max().unwrap(), p.tempo_calls(), None));
    // NDL: the frames a late note may take. Its init must land before the next event's fetch on the
    // shortest tick the song can have, under the longest gatetimer a record or a voice carries (`ndl_room`).
    let g_max = cols.gt.iter().map(|&x| (x & 0x3f) as u32).chain(g_voice.iter().map(|&x| x as u32)).max().unwrap_or(g);
    let ndl_room = lmin.saturating_sub(1 + g_max);

    // ---- command rows (1-based), automation merged into the streams
    let mut cmd_rows: Vec<CmdRow> = Vec::new();
    let mut cmd_index: HashMap<CmdRow, usize> = HashMap::new();
    let words0 = words[0];
    let cmd_row = |cmd_rows: &mut Vec<CmdRow>, cmd_index: &mut HashMap<CmdRow, usize>, vib_pool: &mut Pool,
                       swing_tabs: &mut Vec<u8>, swing_at: &mut Vec<((u8, u16), (usize, usize))>,
                       spd_l: &mut Vec<u8>, spd_r: &mut Vec<u8>, spd_at: &mut HashMap<(u8, u8), usize>,
                       pulse_pool: &mut Pool, filt_pool: &mut Pool, filt_pool2: &mut Pool, wave_base: &HashMap<u16, usize>, notes: &mut Vec<String>,
                       cmd_curve: &mut Vec<(place::Kind, place::Prog)>,
                       t: u8, p1: u8, p2: u8| -> Result<usize, String> {
        // `t` is the save file's number (`crate::cmds`); a row carries the packer's own op, which
        // `handler` names -- the two numberings are separate, and only the save file's moves.
        use crate::cmds as c;
        let key = if t == c::SWING || t == c::TEMPO {
            let speed = if t == c::TEMPO { p1 } else { p.speed };
            let word = if t == c::SWING { p1 as u16 | ((p2 as u16) << 8) } else { words0 };
            let (off, n) = swing_slot(swing_tabs, swing_at, speed, word);
            CmdRow { op: if t == c::TEMPO { 1 } else { 6 }, p1: off as u32, p2: n as u32 }
        } else if t == c::VIBRATO {
            let l = lanes.get(p1 as usize)
                .ok_or_else(|| format!("the VBC{} points at lane {p1}, which the song doesn't have: set its curve.", cmd_place(s, [t, p1, p2])))?;
            // lane 0 is no lane (`lane_at`)
            if p1 == 0 && l.rows.is_empty() {
                return Err(format!("the VBC{} refers to no vibrato curve: set its curve, or remove it.", cmd_place(s, [t, p1, p2])));
            }
            // A Set row goes in as `place_vib` packs it for an instrument, a step from what the
            // curve walks to it from row 0. Entered mid-note it lands off its value by as much as
            // every other row of the curve does, so it is no reason to refuse.
            let pl = place_vib(l, vib_pool, park_stop, Some(p2 as usize))?;
            cmd_curve.push((place::Kind::Vib, place::prog(&pl, place::Src::Lane(p1 as u16))));
            CmdRow { op: 13, p1: pl.cur as u32, p2: 0 }
        } else if t == c::FILTER {
            CmdRow { op: 3, p1: p1 as u32, p2: ((p2 & 0x0f) as u32) << 4 }
        } else if t == c::RPT {
            // CMD_RPT: p1 which program (1 wave, 2 pulse, 3 filter), p2 the pool lane (0 = stop);
            // each kind its own handler under an internal opcode (17 c_fxp, 18 c_rpp, 19 c_rpf)
            match p1 {
                1 => {
                    if p2 == 0 {
                        return Err(format!("the RPT{} stops the wave program, and a wave program can't stop: point it at one of the \
                                            song's wave programs.", cmd_place(s, [t, p1, p2])));
                    }
                    let base = *wave_base.get(&(p2 as u16))
                        .ok_or_else(|| format!("the RPT{} points at lane {p2}, which holds no instrument's wave program: point it at one \
                                                an instrument plays.", cmd_place(s, [t, p1, p2])))?;
                    CmdRow { op: 17, p1: base as u32, p2: 0 }
                }
                2 => {
                    let cur = if p2 == 0 { 0 } else {
                        let l = lanes.get(p2 as usize)
                            .ok_or_else(|| format!("the RPT{} points at lane {p2}, which the song doesn't have.", cmd_place(s, [t, p1, p2])))?;
                        if l.rows.is_empty() { return Err(format!("CMD_RPT pulse lane {p2} is a TABLE lane")); }
                        let rws = rows_of(l);
                        let (mut body, offs, kind, subs) = encode_curve(&rws, l.repeat as usize, true)?;
                        let row_of = (0..offs.len() as u16).map(Some).collect();
                        let term = body.len();
                        let cur = match kind {
                            LoopKind::Jump(dest) => { body.push(0x7f); body.push(dest as u8); let pp = body.len() - 1; pulse_pool.place(&body, Some(pp)) }
                            LoopKind::Stop => { body.push(0xff); pulse_pool.place(&body, None) }
                        };
                        let pl = Placed { cur, base: cur, len: body.len(), page: 0, offs, row_of, term, subs, ..Placed::default() };
                        cmd_curve.push((place::Kind::Pulse, place::prog(&pl, place::Src::Lane(p2 as u16))));
                        cur
                    };
                    CmdRow { op: 18, p1: cur as u32, p2: 0 }
                }
                3 => {
                    let (cur, pg) = if p2 == 0 { (0, 0) } else {
                        let l = lanes.get(p2 as usize)
                            .ok_or_else(|| format!("the RPT{} points at lane {p2}, which the song doesn't have.", cmd_place(s, [t, p1, p2])))?;
                        let pg2 = if o.filt_pages >= 2 { Some(&mut *filt_pool2) } else { None };
                        let rt = lane_routing(filter_law, family, l, routing);
                        let pl = place_filt(l, 0, rt, filt_pool, pg2, park_stop, seed, notes, filt_lo)?;
                        cmd_curve.push((place::Kind::Filt, place::prog(&pl, place::Src::Lane(p2 as u16))));
                        (pl.cur, pl.page)
                    };
                    CmdRow { op: 19, p1: cur as u32, p2: pg as u32 }
                }
                _ => return Err(format!("the RPT{} has kind {p1}, and an RPT's is 1 wave, 2 pulse or 3 filter.", cmd_place(s, [t, p1, p2]))),
            }
        } else if t == c::FROUTE {
            // CMD_FROUTE: p1 the routing mask; the handler c_frout under the
            // internal opcode 21 rebuilds $d417 from the last SETF row's byte | the mask
            CmdRow { op: 21, p1: (p1 & 0x0f) as u32, p2: 0 }
        } else if t == c::VIBSET {
            // the Vibrato's command: on disk p1 = leg | follows << 7,
            // p2 = depth; c_vibset takes the phase machine's compare value, leg - 2, under the
            // internal opcode 23. A command has no delay.
            let (leg, follows) = (p1 & 0x7f, p1 & 0x80);
            vib_values_ok(leg, follows != 0, p2, 0).map_err(|m| format!("the VIB{} has {m}.", cmd_place(s, [t, p1, p2])))?;
            CmdRow { op: 23, p1: (leg - 2) as u32 | follows as u32, p2: p2 as u32 }
        } else if t == c::BND {
            // Lowered with its line by `bend::lower` and never through here.
            return Err("a pitch bend reached the plain command path".into());
        } else if t == c::FX {
            // CMD_FX: p1 the kind, p2 the speed-table index; kind 0 is the reset, its own handler
            // (c_fxreset) under the internal opcode 20. Kind 4 is VIBSET's, and a loaded song
            // carries none (`Song::promote_vib_index`).
            match p1 {
                0 => CmdRow { op: 20, p1: 0, p2: 0 },
                1 | 2 | 3 => {
                    let e = speed_entry(p2).map_err(|e| format!("the FX.{} {e}", cmd_place(s, [t, p1, p2])))?;
                    let fx = [0u32, 2, 6, 3][p1 as usize];
                    CmdRow { op: 16, p1: fx, p2: spd_index(spd_l, spd_r, spd_at, e) as u32 }
                }
                // kind 8, the vibrato skip on the note's fetch frame (c_vskip), opt-in per note
                8 if std::env::var_os("GOC_VSKIP").is_some() => CmdRow { op: 22, p1: 0, p2: 0 },
                _ => return Err(format!("the FX.{} has kind {p1}, and FX. takes kinds 0 to 3 (a vibrato is a VIB).", cmd_place(s, [t, p1, p2]))),
            }
        } else {
            // the rest go to their handler unchanged, under the packer's number for it
            let op = match t {
                c::VOLUME => 2,
                c::MARK => 5,
                c::ADSR => 10,
                c::CUTOFF => 12,
                c::AD => 14,
                c::SR => 15,
                _ => return Err(format!("a command of type {t}{} is one this version of SIDbase doesn't know.", cmd_place(s, [t, p1, p2]))),
            };
            let p1q = if t == c::CUTOFF && o.cut_step > 1 { (((p1 as u32) + o.cut_step / 2) / o.cut_step * o.cut_step).min(255) } else { p1 as u32 };
            CmdRow { op, p1: p1q, p2: p2 as u32 }
        };
        if let Some(&r) = cmd_index.get(&key) {
            return Ok(r);
        }
        cmd_rows.push(key);
        cmd_index.insert(key, cmd_rows.len());
        Ok(cmd_rows.len())
    };
    // The ARP command, lowered per event because its handler depends on where it stands. On a
    // note's row it runs after that note's init and seeds as the init does (c_arp); off one, it
    // points the walker a row before the program, which the walker steps onto that very frame
    // (c_arpm). An empty ARP is each instrument's own arpeggio: on a note's row the init has seeded
    // it already, so it is nothing but under Sticky ARP, where it also clears the selection
    // (c_arpclr / c_arpclrm); off a note it is the sounding record's program again -- `rec`, the
    // voice's last note's, whose columns say which -- or a one-step 0 where it has none. None: no
    // row at all.
    let arp_own = (cols.arp.clone().unwrap_or_default(), cols.arpspd.clone().unwrap_or_default());
    let arp_row = |cmd_rows: &mut Vec<CmdRow>, cmd_index: &mut HashMap<CmdRow, usize>, arp_pool: &mut Pool,
                   cmd_curve: &mut Vec<(place::Kind, place::Prog)>, lane: u8, init: bool, rec: Option<usize>|
                   -> Result<Option<usize>, String> {
        let (cur, spd) = if lane != 0 {
            let l = lanes.get(lane as usize).filter(|l| !l.data.is_empty())
                .ok_or_else(|| format!("the ARP{} refers to lane {lane}, which holds no arpeggio: pick one of the song's arpeggios.",
                                       first_place(s, |c| c[0] == crate::cmds::ARP && c[1] == lane).map_or(String::new(), |(at, _)| at)))?;
            let (body, lo, st0, spd) = arp_body(l)?;
            let abase = arp_pool.place(&body, Some(body.len() - 1));
            let acur = abase + st0;
            let src = place::Src::Lane(lane as u16);
            if !cmd_curve.iter().any(|(k, p)| *k == place::Kind::Arp && p.base == acur as u16 && p.src == src) {
                cmd_curve.push((place::Kind::Arp, arp_prog(abase, body.len(), lo, acur, spd,
                                arp_first_frames(spd, arp_short), src)));
            }
            (acur, spd)
        } else {
            if init && !arp_sticky {
                return Ok(None);
            }
            let own = |c: &Vec<u8>| rec.and_then(|r| c.get(r).copied()).unwrap_or(0) as usize;
            match own(&arp_own.0) {
                // Off a note, a record with no arpeggio takes the packer's one-step 0: parked, the
                // walker would leave the pitch on the arpeggio's last offset, where its first step
                // writes the note's own
                0 if !init => {
                    let abase = arp_pool.place(&[0, 0x7f, 0], Some(2));
                    if !cmd_curve.iter().any(|(k, p)| *k == place::Kind::Arp && p.base == abase as u16) {
                        cmd_curve.push((place::Kind::Arp, arp_prog(abase, 3, 0, abase, 0, 1, place::Src::Packer)));
                    }
                    (abase, 0)
                }
                cur => (cur, if cur != 0 { own(&arp_own.1) } else { 0 }),
            }
        };
        let op = match (lane == 0 && arp_sticky, init) {
            (false, true) => 28,
            (false, false) => 29,
            (true, true) => 30,
            (true, false) => 31,
        };
        // off a note, the row before the program's first: the pool's first byte is a marker, so
        // no program starts at row 1 and that row is never the parked 0
        let p1 = if init || cur == 0 { cur } else { cur - 1 };
        let key = CmdRow { op, p1: p1 as u32, p2: spd as u32 };
        if let Some(&r) = cmd_index.get(&key) {
            return Ok(Some(r));
        }
        cmd_rows.push(key);
        cmd_index.insert(key, cmd_rows.len());
        Ok(Some(cmd_rows.len()))
    };
    // A pitch bend's line, as the row that starts it.
    let line_row = |cmd_rows: &mut Vec<CmdRow>, cmd_index: &mut HashMap<CmdRow, usize>, spd_l: &mut Vec<u8>, spd_r: &mut Vec<u8>,
                    spd_at: &mut HashMap<(u8, u8), usize>, tgt_at: &mut HashMap<(u8, u8), usize>,
                    bnp: &mut Vec<[u16; 3]>, bnp_at: &mut HashMap<[u16; 3], usize>,
                    bnl: &mut Vec<[u32; 3]>, bnl_at: &mut HashMap<[u32; 3], usize>, line: bend::Line| -> Result<usize, String> {
        let key = match line {
            bend::Line::Bend { rate, freq } => CmdRow {
                op: 24,
                p1: spd_index(spd_l, spd_r, spd_at, ((rate >> 8) as u8, rate as u8)) as u32,
                p2: spd_index(spd_l, spd_r, tgt_at, ((freq >> 8) as u8, freq as u8)) as u32,
            },
            bend::Line::Porta { up, rate } => CmdRow {
                op: 16,
                p1: if up { 2 } else { 6 },
                p2: spd_index(spd_l, spd_r, spd_at, ((rate >> 8) as u8, rate as u8)) as u32,
            },
            bend::Line::Stop => CmdRow { op: 20, p1: 0, p2: 0 },
            bend::Line::Pitch { up, step, k, freq, calls } => CmdRow {
                op: if up { 25 } else { 26 },
                p1: *bnp_at.entry([step, k, freq]).or_insert_with(|| {
                    bnp.push([step, k, freq]);
                    bnp.len()
                }) as u32,
                p2: calls as u32,
            },
            bend::Line::Layered { rate, off, calls } => {
                let r = [rate as u32 & 0xff_ffff, off as u32, calls as u32];
                CmdRow {
                    op: 27,
                    p1: *bnl_at.entry(r).or_insert_with(|| {
                        bnl.push(r);
                        bnl.len()
                    }) as u32,
                    p2: 0,
                }
            }
        };
        if bnp.len() > CAP_BEND_RECS || bnl.len() > CAP_BEND_RECS {
            // a command's byte names a record
            return Err(format!("the song's pitch bends make {} different lines, and a song holds {CAP_BEND_RECS} at most: \
                                remove some, or make more of them alike.", bnp.len().max(bnl.len())));
        }
        if let Some(&r) = cmd_index.get(&key) {
            return Ok(r);
        }
        cmd_rows.push(key);
        cmd_index.insert(key, cmd_rows.len());
        Ok(cmd_rows.len())
    };

    // ---- bake the streams
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let bump = |counts: &mut BTreeMap<&'static str, usize>, k: &'static str, n: usize| *counts.entry(k).or_insert(0) += n;
    let mut seqs: Vec<Vec<u8>> = Vec::new();
    let mut seq_index: HashMap<Vec<u8>, usize> = HashMap::new();
    let mut ols: [Vec<u8>; 3] = Default::default();
    let mut loop_at_byte = [0usize; 3];
    // Where each sequence, orderlist entry and command row plays, for the caps report. A tick's
    // clip is read off the painted pieces rather than the entry carrying it: the clip-boundary
    // stagger moves events into the entry before theirs.
    let clip_at = |v: usize, t: u32| -> Option<usize> {
        allsegs[v].iter().find(|g| g.0 <= t as i64 && (t as i64) < g.0 + g.4).map(|g| g.5)
    };
    let mut seq_uses: Vec<Vec<CapUse>> = Vec::new();
    let mut ol_uses: [Vec<CapUse>; 3] = Default::default();
    let mut cmd_uses: Vec<Vec<CapUse>> = Vec::new();
    let use_row = |cmd_uses: &mut Vec<Vec<CapUse>>, row: usize, u: CapUse| {
        if cmd_uses.len() < row {
            cmd_uses.resize(row, Vec::new());
        }
        cmd_uses[row - 1].push(u);
    };
    let seq_use = |seq_uses: &mut Vec<Vec<CapUse>>, ol_uses: &mut [Vec<CapUse>; 3], si: usize, u: CapUse| {
        if seq_uses.len() <= si {
            seq_uses.resize(si + 1, Vec::new());
        }
        seq_uses[si].push(u.clone());
        ol_uses[u.voice as usize].push(u);
    };
    let fits_shared = |v: usize| -> bool {
        let (mut ln, mut cur): (usize, Option<u8>) = (2, None);
        for (n, e) in entries[v].iter().enumerate() {
            let want = if opts_out(&e.st) { 0 } else { e.tr };
            if Some(want) != cur || n == loop_entry[v] {
                ln += 2;
                cur = Some(want);
            }
            ln += 1;
        }
        ln <= 255
    };
    let mut fused_log: Vec<String> = Vec::new();
    let mut fused_slides: HashMap<(usize, u32), fuse::Fused> = HashMap::new();
    let mut fused_any = 0usize;
    if o.freq_gen && p.freq_table != 0 {
        // FREQ_GEN against `params.freq_table`
        return Err("Generate the frequency table, on the Export page, makes GoatTracker's table, and this song plays SidFactory2's: \
                    switch it off, or set the song's Frequency table to GoatTracker.".into());
    }
    if o.freq_gen && p.tuning != 0 {
        // FREQ_GEN against `params.tuning`
        return Err(format!("Generate the frequency table, on the Export page, makes GoatTracker's table as it is, and this song's Tuning \
                            moves it {:+} cents: switch it off, or set the Tuning to 0.", p.tuning));
    }
    let fuse_debug = std::env::var_os("FUSE_DEBUG").is_some();
    // GLIDE_FUSED lowers a slide into the 1.7 ramp note by note, simulating the ramp from record
    // bytes 16-18. Nothing holds them -- a CensorEd vibrato loads as a curve, and the generator's
    // knobs are the Vibrato's -- so no instrument has a ramp to fuse into.
    let fuse_rec = rec;
    for v in 0..3 {
        // the record of the voice's last note init, in play order: what an empty ARP off a note
        // goes back to (a tie or a glide inits nothing, so the arpeggio they hold is that note's)
        let mut arp_rec: Option<usize> = None;
        // GOC_BAKE: every placement's transpose baked into its stream, to price TRANSPOSE
        let share = fits_shared(v) && std::env::var_os("GOC_BAKE").is_none();
        if !share {
            notes.push(format!("voice {v}: the shared orderlist would not fit -- baked per placement"));
        }
        // GOC_BAKE: init clears v_trans, so a voice starts at transpose 0 and a fully
        // baked song needs no $fe pair at all -- which is what lets TRANSPOSE unbind
        let mut cur_tr: Option<u8> = if std::env::var_os("GOC_BAKE").is_some() { Some(0) } else { None };
        let mut sim = fuse_tick.map(|_| fuse::VoiceSim::new(&ftab_words, &fuse_rec));
        // The loop target: when the transpose in force at the $ff already equals the loop
        // entry's, the pair restates a value v_trans holds and the target points past it.
        let play_trs: Vec<u8> = entries[v].iter().map(|e| if opts_out(&e.st) || !share { 0 } else { e.tr }).collect();
        let final_tr = play_trs.last().copied().unwrap_or(0);
        for (n, e) in entries[v].iter().enumerate() {
            let (tr, st, cl, t0) = (e.tr, &e.st, &e.cl, e.t0);
            let oo = opts_out(st);
            let bake = oo || !share;
            let (bake_tr, play_tr) = if bake { (tr, 0) } else { (0, tr) };
            if oo {
                bump(&mut counts, "optout_clip", 1);
            }
            if bake && tr != 0 {
                bump(&mut counts, "baked_clip", 1);
            }
            let mut stream: Vec<u8> = Vec::new();
            let mut last_ins: Option<usize> = None;
            let mut sticky_dur: Option<usize> = None;
            let nsteps = st.len() / 4;
            let mut i = 0usize;
            // a clip whose stream would pass a sequence's 255 bytes is packed as more than one
            // sequence -- the orderlist carries each part in turn, the later parts restate the
            // sticky instrument and duration; `split_parts` counts the parts already emitted
            let mut split_parts = 0usize;
            let mut part_t0 = t0;
            while i < nsteps {
                let mut cmd = (cl[3 * i], cl[3 * i + 1], cl[3 * i + 2]);
                if cmd.0 == crate::cmds::BND {
                    cmd = (0, 0, 0);   // its line's row comes from `lines`, below
                }
                // CUT_START: a clip's CUTOFF the restarting voice took over
                let moved = |k: usize| cl[3 * k] == crate::cmds::CUTOFF && cut_drop.contains(&(v, t0 + k as u32));
                if moved(i) {
                    cmd = (0, 0, 0);
                }
                let mut a: Vec<(u8, u8, u8)> = autotick[v].get(&(t0 + i as u32)).cloned().unwrap_or_default();
                let mut j = i + 1;
                while j < nsteps && st[4 * j] == 0 && (cl[3 * j] == 0 || moved(j)) && st[4 * j + 1] & 0x80 == 0
                    && !autotick[v].contains_key(&(t0 + j as u32)) && !nst_at.contains_key(&(v, t0 + j as u32)) {
                    // (a hold step flagged $80 is a key-on: its own event)
                    j += 1;
                }
                let nt = st[4 * i];
                let (fl, ins, gl) = (st[4 * i + 1], st[4 * i + 2], st[4 * i + 3]);
                // ---- GLIDE_FUSED: drive the simulated voice through this event; a glide gets its curve here
                let mut fused_cursor = 0usize;
                let mut fused_page = 1u8;
                if let (Some(sim), Some(ft)) = (sim.as_mut(), fuse_tick) {
                    if is_note(nt) || nt == 0x60 {
                        let frame = ((t0 + i as u32) * ft) as usize;
                        let snote = if fl & 0x40 != 0 { nt } else { nt.wrapping_add(tr) };
                        if nt == 0x60 {
                            sim.gateoff(frame);
                        } else if fl & 0x80 != 0 {
                            sim.tie(frame, snote, ins);
                        } else if (fl & 0x10) != 0 && (gl != 0 || s.instr_glide[ins as usize] != 0) {
                            let rate = if gl != 0 { gl } else { s.instr_glide[ins as usize] };
                            if let Some(k) = (i..j).find(|&k| cl[3 * k] == crate::cmds::VIBRATO) {
                                return Err(format!("the VBC{} stands on a note that slides, and under the fused glide rule a slide is part \
                                                    of the vibrato curve: move the VBC to a step without a slide, or pick another Glide \
                                                    rule.", tick_place(s, v, t0 + k as u32)));
                            }
                            let prev_note = sim.v_note;
                            sim.glide(frame, snote, ins, rate as u32);
                            let own = sim.fused_curve(frame, 4000);
                            let whole = o.fused_slides.as_ref().and_then(|f| f.get(&(v, t0 + i as u32)));
                            let res = whole.cloned().unwrap_or(own);
                            fused_slides.insert((v, t0 + i as u32), res.clone());
                            let mut why: Option<String> = None;
                            let mut body_len = 0usize;
                            let mut finfo: Option<fuse::FusedInfo> = None;
                            match res {
                                None => why = Some("no loop within 4000 frames".into()),
                                Some((frows, frep, info)) => {
                                    let (mut body, _offs, kind_, _) = encode_curve(&frows, frep, park_stop)?;
                                    let patch = match kind_ {
                                        LoopKind::Jump(dest) => {
                                            body.push(0x7f);
                                            body.push(dest as u8);
                                            Some(body.len() - 1)
                                        }
                                        LoopKind::Stop => {
                                            body.push(0xff);
                                            None
                                        }
                                    };
                                    if vib_pool.has(&body, patch) || vib_pool.len() + body.len() <= 255 {
                                        fused_cursor = vib_pool.place(&body, patch);
                                    } else if o.vib_pages >= 2 && (vib_pool2.has(&body, patch) || vib_pool2.len() + body.len() <= 255) {
                                        // the second page: a whole curve per page, its cursor
                                        // relative to vtab+256, the `$b6 nn` prefix
                                        fused_cursor = vib_pool2.place(&body, patch);
                                        fused_page = 2;
                                    } else {
                                        why = Some(format!("vibrato pool full: {} + {} B > 255{}", vib_pool.len(), body.len(),
                                                           if o.vib_pages >= 2 { format!(" and the second page {} + {} B > 255", vib_pool2.len(), body.len()) } else { String::new() }));
                                    }
                                    body_len = body.len();
                                    finfo = Some(info);
                                }
                            }
                            let pn = prev_note.map_or("None".to_string(), |x| x.to_string());
                            match why {
                                None => {
                                    sim.commit_fused(snote);
                                    fused_any += 1;
                                    let fi = finfo.unwrap();
                                    fused_log.push(format!(
                                        "FUSED   v{} tick {:5} frame {:5}  {:>3} -> {:<3} rate {:3}  cursor {:3}{}  {:3} B  slide {} frames, loop at {}, first row {:+} (register held {:+})",
                                        v, t0 + i as u32, frame, pn, snote, rate, fused_cursor, if fused_page == 2 { " (page 2)" } else { "" }, body_len,
                                        fi.arrival.map_or("?".to_string(), |a| (a + 1).to_string()), fi.loop_at, fi.first - fi.reg_offset, fi.reg_offset
                                    ));
                                }
                                Some(w) => {
                                    fused_slides.insert((v, t0 + i as u32), None);
                                    sim.commit_chain(snote);
                                    fused_log.push(format!(
                                        "SPILLED v{} tick {:5} frame {:5}  {:>3} -> {:<3} rate {:3}  -- {} (the chain, fx 3)",
                                        v, t0 + i as u32, frame, pn, snote, rate, w
                                    ));
                                }
                            }
                            if fuse_debug {
                                let n = sim.log.len();
                                for (fr, what) in &sim.log[n.saturating_sub(4)..] {
                                    fused_log.push(format!("  # {fr:5} {what}"));
                                }
                            }
                        } else {
                            sim.plain(frame, snote, ins);
                        }
                    }
                }
                let fk = fold_key.get(&(v, t0 + i as u32)).cloned();
                if fk.is_some() {
                    let kept: Vec<(u8, u8, u8)> = a.iter().filter(|x| !FOLD_OPS.contains(&x.0)).copied().collect();
                    bump(&mut counts, "folded", a.len() - kept.len() + if FOLD_OPS.contains(&cmd.0) { 1 } else { 0 });
                    a = kept;
                    if FOLD_OPS.contains(&cmd.0) {
                        cmd = (0, 0, 0);
                    }
                }
                let mut rows: Vec<usize> = Vec::new();
                let at = t0 + i as u32;
                // NST's prefix: after the instrument and a late note's `$b7 nn`, whose late fetch is the one that
                // steps on to it, and ahead of the glide, accent and key-on, which no prefix follows
                let switches = nst_at.get(&(v, at)).map_or(Vec::new(), |op| nst.prefix(*op));
                // ARP's form: does this event init a note (no tie, no glide), and whose record
                let init = is_note(nt) && fl & 0x90 == 0;
                let note_rec = if init { Some(match &fk { Some(k) => dense[k], None => dense[&variant[&(ins, v)]] }) } else { None };
                for (x, auto) in a.iter().map(|x| (*x, true)).chain((cmd.0 != 0).then_some((cmd, false))) {
                    let row = if x.0 == crate::cmds::ARP {
                        if !arp_on {
                            bump(&mut counts, "arp_off", 1);
                            continue;
                        }
                        arp_row(&mut cmd_rows, &mut cmd_index, &mut arp_pool, &mut cmd_curve, x.1, init, note_rec.or(arp_rec))?
                    } else if let (crate::cmds::CUTOFF, Some(&start)) = (x.0, cut_at.get(&(v, at))) {
                        let p1 = cut_q(x.1);
                        let key = CmdRow { op: 32, p1: p1 as u32, p2: p1.wrapping_sub(start) as u32 };
                        Some(*cmd_index.entry(key).or_insert_with(|| {
                            cmd_rows.push(key);
                            cmd_rows.len()
                        }))
                    } else {
                        Some(cmd_row(&mut cmd_rows, &mut cmd_index, &mut vib_pool, &mut swing_tabs, &mut swing_at, &mut spd_l, &mut spd_r, &mut spd_at, &mut pulse_pool, &mut filt_pool, &mut filt_pool2, &rp_base, &mut notes, &mut cmd_curve, x.0, x.1, x.2)?)
                    };
                    if let Some(r) = row {
                        rows.push(r);
                        use_row(&mut cmd_uses, r, CapUse { voice: v as u8, tick: at, clip: clip_at(v, at), cmd: Some(x), auto });
                    }
                }
                if init {
                    arp_rec = note_rec;
                }
                if let Some(&line) = lines.get(&(v, t0 + i as u32)) {
                    rows.push(line_row(&mut cmd_rows, &mut cmd_index, &mut spd_l, &mut spd_r, &mut spd_at, &mut tgt_at, &mut bnp, &mut bnp_at, &mut bnl, &mut bnl_at, line)?);
                    use_row(&mut cmd_uses, *rows.last().unwrap(), CapUse { voice: v as u8, tick: at, clip: clip_at(v, at), cmd: None, auto: false });
                    if rows.len() > 2 {
                        return Err(format!("a pitch bend's line starts{}, where the voice already has two commands, and a voice plays \
                                            two a tick at most: move one of them, or the bend, to another tick.", tick_place(s, v, at)));
                    }
                }
                if !a.is_empty() {
                    bump(&mut counts, "auto_merged", a.len());
                    if nt == 0 && cmd.0 == 0 {
                        bump(&mut counts, "auto_hold_event", 1);
                    }
                }
                if rows.len() == 2 {
                    bump(&mut counts, "chain", 1);
                    chained += 1;
                }
                let mut ticks = j - i;
                let mut first = true;
                while ticks > 0 {
                    let chunk = ticks.min(16);
                    let (ins_before, dur_before, counts_before) = (last_ins, sticky_dur, counts.clone());
                    let mut pre: Vec<u8> = Vec::new();
                    if first {
                        for &r in rows.iter() {
                            if r <= 64 {
                                pre.push((0xc0 + r - 1) as u8);
                            } else {
                                pre.push(0xbf);                     // CMD_ESC: `$bf nn`, row nn (65-255)
                                pre.push(r as u8);
                                bump(&mut counts, "cmd_esc", 1);
                            }
                        }
                    }
                    let mut tie = false;
                    let term: u8;
                    if first && is_note(nt) {
                        let term_note = if fl & 0x40 != 0 { nt } else { nt.wrapping_add(bake_tr) };
                        if !(0x01..=0x6f).contains(&term_note) {
                            let past = if (bake_tr as i8) > 0 { format!("past {}, the highest", note_name(0x6f)) } else { format!("below {}, the lowest", note_name(1)) };
                            return Err(format!("the clip's transpose of {:+} takes the {}{} {past} note: transpose the clip less, or move \
                                                the note.", bake_tr as i8, note_name(nt), tick_place(s, v, t0 + i as u32)));
                        }
                        let di = match &fk {
                            Some(k) => dense[k],
                            None => dense[&variant[&(ins, v)]],
                        };
                        if Some(di) != last_ins {
                            let held = last_ins.is_none() && ins_route && recs.len() <= 128 && o.held.contains(&(v as u8, at));
                            if held {
                                pre.extend([0xb0, di as u8 | 0x80]);
                                bump(&mut counts, "instr_esc", 1);
                                bump(&mut counts, "ins_held", 1);
                            } else if di < 16 {
                                pre.push(0xa0 + di as u8);
                            } else {
                                pre.push(0xb0);
                                pre.push(di as u8);
                                bump(&mut counts, "instr_esc", 1);
                            }
                            last_ins = Some(di);
                        }
                        // NDL: a late note's `$b7 nn`, from the step's delay (flag bits 1-3).
                        // After the instrument, where the player's stage-3 test reads it, and
                        // before the glide, accent or key-on it chains to.
                        let late = (fl >> 1) & 7;
                        if late != 0 {
                            // walked only where a note is refused: every edit packs every late note
                            let place = || tick_place(s, v, t0 + i as u32);
                            // the gatetimer is the instrument's Gate lead
                            if late as u32 > ndl_room {
                                return Err(format!("the note{here} is {} late, and the shortest tick ({}) and the longest Gate lead ({}) \
                                                    leave room for {}: put the note {} its step.", frames(late as u32), frames(lmin),
                                                   frames(g_max as u32), frames(ndl_room), if ndl_room == 0 { "on" } else { "nearer" },
                                                   here = place()));
                            }
                            // its slides are simulated from the notes' on-time frames
                            if glide_fused {
                                return Err(format!("a late note can't play under the fused glide rule, which times its slides from the \
                                                    notes' own steps, and the note{here} is {} late: put it on its step, or pick another \
                                                    Glide rule.", frames(late as u32), here = place()));
                            }
                            if family == Family::Sf2 && !o.low_raster && (fl & 0x81) == 0x81 {
                                return Err(format!("a late tie that raises the gate can't play under the SidFactory2 origin, which raises \
                                                    it on the tick, and the tie{here} is {} late: put it on its step.", frames(late as u32),
                                                   here = place()));
                            }
                            // its commands run with its init, and a tempo the tick's reload has already read
                            // would change the tempo a tick late
                            if std::iter::once(cmd.0).chain(a.iter().map(|e| e.0)).any(|t| t == crate::cmds::TEMPO || t == crate::cmds::SWING) {
                                return Err(format!("a tempo or swing change on a late note would take effect a tick late, and the note{here} \
                                                    is {} late: put it on its step, or move the change to a tick with no late note.",
                                                   frames(late as u32), here = place()));
                            }
                            pre.push(0xb7);
                            pre.push(late);
                            bump(&mut counts, "ndl", 1);
                        }
                        pre.extend(&switches);
                        if (fl & 0x81) == 0x81 {
                            // A tie that also raises the gate ($01 on a tie step): SidFactory2's
                            // tie to a different note. `$b4` goes before the `$9x`, and the decoder takes
                            // the key-on and then the tie. It shares the $bx stage with the glide and accent
                            // prefixes: the player plays a tie before a glide (`bmi .tie`), so a glide flag
                            // on the same step lowers to nothing, and an accent on a tie is refused as below.
                            if gl & 0xf0 != 0 && fl & 0x10 == 0 {
                                return Err("accent on a tie step".into());
                            }
                            pre.push(0xb4);
                            bump(&mut counts, "keyon", 1);
                        } else if fl & 0x10 != 0 && fl & 0x20 != 0 {
                            // the glide byte is a 1-based speed-table index (a 16-bit
                            // or note-relative toneporta rate); the chain form only
                            pre.push(0xb2);
                            let e = speed_entry(gl).map_err(|e| format!("the glide on the note{} {e}", tick_place(s, v, t0 + i as u32)))?;
                            pre.push(spd_index(&mut spd_l, &mut spd_r, &mut spd_at, e) as u8);
                            bump(&mut counts, "glide", 1);          // the GLIDE code path decodes $b2 (fx 3)
                            bump(&mut counts, "glide_index", 1);
                        } else if fl & 0x10 != 0 {
                            if fused_cursor != 0 {
                                pre.push(if fused_page == 2 { 0xb6 } else { 0xb5 });
                                pre.push(fused_cursor as u8);
                                bump(&mut counts, "glide_fused", 1);
                                if fused_page == 2 { bump(&mut counts, "glide_fused2", 1); }
                            } else if gl != 0 || s.instr_glide[ins as usize] == 0 {
                                let rate = if gl != 0 { gl } else { s.instr_glide[ins as usize] };
                                pre.push(0xb2);
                                pre.push(spd_index(&mut spd_l, &mut spd_r, &mut spd_at, (0, rate)) as u8);
                            } else {
                                // $b1: the instrument's default rate, resolved at tick 0 from the
                                // ins_glide column by the GLIDE_DEFAULT code path.
                                pre.push(0xb1);
                                glide_default.insert(ins);
                                bump(&mut counts, "glide_default", 1);
                            }
                            bump(&mut counts, "glide", 1);
                        } else if gl & 0xf0 != 0 {
                            // Accent: the glide byte's high nibble on a non-glide step, the
                            // stream's `$b3 nn`; refused on a tie (the tie code path never clears
                            // v_newacc).
                            if fl & 0x80 != 0 {
                                return Err("accent on a tie step".into());
                            }
                            pre.push(0xb3);
                            pre.push(gl);
                            bump(&mut counts, "accent", 1);
                        }
                        tie = fl & 0x80 != 0;
                        if tie {
                            bump(&mut counts, "tie", 1);
                        }
                        term = term_note;
                    } else if first && nt == 0x60 {
                        pre.extend(&switches);
                        term = 0x7f;
                    } else {
                        if first {
                            pre.extend(&switches);
                        }
                        if first && nt == 0 && fl & 0x80 != 0 {
                            // a hold step flagged $80 is GT's `+++` key-on -- the $b4 prefix, the
                            // gate rises on the fetch frame (the KEYON code path)
                            pre.push(0xb4);
                            bump(&mut counts, "keyon", 1);
                        }
                        term = 0x7e;
                    }
                    if Some(chunk) != sticky_dur || tie {
                        pre.push((if tie { 0x90 } else { 0x80 }) + chunk as u8 - 1);
                        sticky_dur = Some(chunk);
                        bump(&mut counts, "dur_bytes", 1);
                    }
                    if !stream.is_empty() && stream.len() + pre.len() + 2 > 255 {
                        // the split: this part ends here (its `0x00` end byte peeked like any
                        // sequence end), the event is re-encoded at the head of the next part
                        // with the prefixes a sequence start needs
                        let mut part = std::mem::take(&mut stream);
                        part.push(0x00);
                        let si = match seq_index.get(&part) {
                            Some(&k) => k,
                            None => { seq_index.insert(part.clone(), seqs.len()); seqs.push(part); seqs.len() - 1 }
                        };
                        if split_parts == 0 {
                            let at_loop = n == loop_entry[v];
                            let loop_needs_pair = play_tr != final_tr;
                            if Some(play_tr) != cur_tr || (at_loop && loop_needs_pair) {
                                if at_loop && loop_needs_pair { loop_at_byte[v] = ols[v].len(); }
                                ols[v].push(0xfe); ols[v].push(play_tr); cur_tr = Some(play_tr);
                                bump(&mut counts, "transpose_pair", 1);
                            }
                            if at_loop && !loop_needs_pair { loop_at_byte[v] = ols[v].len(); bump(&mut counts, "loop_skips_pair", 1); }
                        }
                        ols[v].push(si as u8);
                        seq_use(&mut seq_uses, &mut ol_uses, si, CapUse { voice: v as u8, tick: part_t0, clip: clip_at(v, part_t0), ..Default::default() });
                        part_t0 = t0 + i as u32;
                        split_parts += 1;
                        notes.push(format!("voice {v} tick {}: the clip's stream passed 255 bytes; split at tick {} (part {} is sequence {si})", t0, t0 + i as u32, split_parts));
                        bump(&mut counts, "split", 1);
                        last_ins = None;
                        sticky_dur = None;
                        let _ = (ins_before, dur_before);
                        counts = counts_before;
                        continue;
                    }
                    stream.extend_from_slice(&pre);
                    stream.push(term);
                    bump(&mut counts, "events", 1);
                    ticks -= chunk;
                    first = false;
                }
                i = j;
            }
            stream.push(0x00);   // end of sequence (peeked, never fetched)
            if stream.len() > 255 {
                return Err(format!("sequence of {} bytes (v_pattptr is one byte)", stream.len()));
            }
            for (&t, evs) in &autotick[v] {
                if t0 <= t && t < t0 + nsteps as u32 {
                    bump(&mut counts, "auto_covered", evs.len());
                }
            }
            let si = match seq_index.get(&stream) {
                Some(&k) => k,
                None => {
                    seq_index.insert(stream.clone(), seqs.len());
                    seqs.push(stream.clone());
                    seqs.len() - 1
                }
            };
            let at_loop = n == loop_entry[v];
            let loop_needs_pair = play_tr != final_tr;
            if split_parts == 0 {   // a split clip's first part carried the pair and the loop target
                if Some(play_tr) != cur_tr || (at_loop && loop_needs_pair) {
                    if at_loop && loop_needs_pair {
                        loop_at_byte[v] = ols[v].len();
                    }
                    ols[v].push(0xfe);
                    ols[v].push(play_tr);
                    cur_tr = Some(play_tr);
                    bump(&mut counts, "transpose_pair", 1);
                }
                if at_loop && !loop_needs_pair {
                    loop_at_byte[v] = ols[v].len();
                    bump(&mut counts, "loop_skips_pair", 1);
                }
            }
            ols[v].push(si as u8);
            seq_use(&mut seq_uses, &mut ol_uses, si, CapUse { voice: v as u8, tick: part_t0, clip: clip_at(v, part_t0), ..Default::default() });
        }
        ols[v].push(0xff);
        ols[v].push(loop_at_byte[v] as u8);
    }
    let placed_auto = counts.get("auto_covered").copied().unwrap_or(0);
    let total_auto: usize = autotick.iter().map(|x| x.values().map(|e| e.len()).sum::<usize>()).sum();
    if placed_auto != total_auto {
        notes.push(format!("{} of {} automation lane events land outside the arrangement and were dropped", total_auto - placed_auto, total_auto));
    }
    if let Some(&n) = counts.get("arp_off") {
        notes.push(format!("{n} ARP command(s) not played: the Arpeggio lane setting is off"));
    }

    // ---- the worst-case frame shape, detected and reported: a tick on which all three voices
    // resolve a sequence boundary while three notes init, and how many carry commands.
    let mut ends: [BTreeMap<u32, (bool, usize)>; 3] = Default::default();
    for v in 0..3 {
        for e in &entries[v] {
            let nsteps = e.st.len() / 4;
            let mut last = 0usize;
            for i in 0..nsteps {
                if e.st[4 * i] != 0 || e.cl[3 * i] != 0 || autotick[v].contains_key(&(e.t0 + i as u32)) {
                    last = i;
                }
            }
            let nt = e.st[4 * last];
            let ncmd = if e.cl[3 * last] != 0 { 1 } else { 0 } + autotick[v].get(&(e.t0 + last as u32)).map_or(0, |x| x.len());
            ends[v].insert(e.t0 + last as u32, (is_note(nt), ncmd));
        }
    }
    let tri: Vec<u32> = ends[0].keys().filter(|t| ends[1].contains_key(t) && ends[2].contains_key(t)).copied().collect();
    let tri_notes: Vec<u32> = tri.iter().copied().filter(|t| (0..3).all(|v| ends[v][t].0)).collect();
    let mut tri_cmds: Vec<(usize, u32)> = tri_notes
        .iter()
        .copied()
        .filter(|t| (0..3).any(|v| ends[v][t].1 != 0))
        .map(|t| ((0..3).map(|v| ends[v][&t].1).sum(), t))
        .collect();
    tri_cmds.sort_by(|a, b| b.cmp(a));
    let tri_worst = tri_cmds.first().copied();
    for &(ncmd, t) in tri_cmds.iter().take(8) {
        notes.push(format!("tick {t}: three sequence boundaries and three note inits WITH {ncmd} command(s) -- the frame shape that costs the most cycles; the clip-boundary stagger is the lever (off by default)"));
    }
    // The start point (`Opts::start`): the rows the export's `init` runs before its first tick, each
    // beside its voice's offset, and the swing's index where it stood there -- in the table the last
    // tempo or swing row leaves, or the song's own. Interned before the caps, which count them.
    let mut start_rows: Vec<u8> = Vec::new();
    let mut start_len = base_len;
    for &(v, k) in &o.start {
        // a Sticky ARP's selection in force there: set before any note, as on a note's row
        let row = if k[0] == crate::cmds::ARP {
            match arp_on.then(|| arp_row(&mut cmd_rows, &mut cmd_index, &mut arp_pool, &mut cmd_curve, k[1], true, None)).transpose()?.flatten() {
                Some(r) => r,
                None => continue,
            }
        } else {
            cmd_row(&mut cmd_rows, &mut cmd_index, &mut vib_pool, &mut swing_tabs, &mut swing_at, &mut spd_l, &mut spd_r, &mut spd_at, &mut pulse_pool, &mut filt_pool, &mut filt_pool2, &rp_base, &mut notes, &mut cmd_curve, k[0], k[1], k[2])?
        };
        if let Some(r) = cmd_rows.get(row - 1).filter(|r| r.op == 1 || r.op == 6) {
            start_len = r.p2 as usize;
        }
        start_rows.extend([7 * v, row as u8]);
    }
    // ...and what the song is in the middle of there that nothing above has (`Opts::start_needs`): a row
    // each that no voice runs, and one `init` runs last for the cutoff program's page
    for &h in &o.start_needs {
        let key = match h {
            StartNeed::Instr(_) => continue,
            StartNeed::Cmd(k) if k[0] == crate::cmds::ARP => {
                arp_row(&mut cmd_rows, &mut cmd_index, &mut arp_pool, &mut cmd_curve, k[1], k[1] != 0, None)?;
                continue;
            }
            StartNeed::Cmd(k) => {
                cmd_row(&mut cmd_rows, &mut cmd_index, &mut vib_pool, &mut swing_tabs, &mut swing_at, &mut spd_l, &mut spd_r, &mut spd_at, &mut pulse_pool, &mut filt_pool, &mut filt_pool2, &rp_base, &mut notes, &mut cmd_curve, k[0], k[1], k[2])?;
                continue;
            }
            StartNeed::Line(l) => {
                line_row(&mut cmd_rows, &mut cmd_index, &mut spd_l, &mut spd_r, &mut spd_at, &mut tgt_at, &mut bnp, &mut bnp_at, &mut bnl, &mut bnl_at, l)?;
                continue;
            }
            StartNeed::Slide(fx, rate) => CmdRow { op: 16, p1: fx as u32, p2: spd_index(&mut spd_l, &mut spd_r, &mut spd_at, rate) as u32 },
            StartNeed::CutStart => CmdRow { op: 32, p1: 0, p2: 0 },
            StartNeed::Page(p) => CmdRow { op: 19, p1: 0, p2: p as u32 },
        };
        let row = *cmd_index.entry(key).or_insert_with(|| {
            cmd_rows.push(key);
            cmd_rows.len()
        });
        if key.op == 19 {
            start_rows.extend([0, row as u8]);
        }
    }
    let start_phase = (o.swung % start_len.max(1) as u32) as u8;
    let cmd_cap = if o.cmd_esc { CAP_CMD_ESC } else { CAP_CMD };
    // ---- the caps report, built before the first check below can refuse.
    //
    // A song over a cap returns no `Packed`, so a report read off one is missing for exactly the
    // songs a composer needs it for. The composition is the placement map's and not a sum over
    // records: the pools and the merged wave table dedup by exact content, so several records
    // share one window and summing per record counts those rows once per sharer. The distinct
    // windows add up to the table's own length.
    //
    // The table order is the check order below, so `Caps::over()` names the same table the
    // refusal does; a reordering here makes the two disagree on a song over two caps at once.
    let caps = {
        // base -> (length, the records' instruments sharing it)
        let mut wave_w: BTreeMap<usize, (usize, Vec<u8>)> = BTreeMap::new();
        let mut pulse_w: BTreeMap<usize, (usize, Vec<u8>)> = BTreeMap::new();
        let mut vib_w: BTreeMap<usize, (usize, Vec<u8>)> = BTreeMap::new();
        let mut filt_w: BTreeMap<usize, (usize, Vec<u8>)> = BTreeMap::new();
        let mut arp_w: BTreeMap<usize, (usize, Vec<u8>)> = BTreeMap::new();
        let mut filt2_w: BTreeMap<usize, (usize, Vec<u8>)> = BTreeMap::new();
        for r in &places {
            for (m, base, len, page) in [(&mut wave_w, r.wave.base, r.wave.len, 0u8),
                                         (&mut pulse_w, r.pulse.base, r.pulse.len, r.pulse.page),
                                         (&mut vib_w, r.vib.base, r.vib.len, r.vib.page),
                                         (&mut filt_w, r.filt.base, r.filt.len, r.filt.page),
                                         (&mut arp_w, r.arp.base, r.arp.len, r.arp.page)] {
                if base != 0 && page == 0 {
                    m.entry(base as usize).or_insert((len as usize, Vec::new())).1.push(r.instr);
                }
            }
            if r.filt.base != 0 && r.filt.page == 1 {
                filt2_w.entry(r.filt.base as usize).or_insert((r.filt.len as usize, Vec::new())).1.push(r.instr);
            }
        }
        // a program a command placed occupies rows no record owns -- the empty `instrs` case
        for w in &cmd_wave {
            if w.base != 0 { wave_w.entry(w.base as usize).or_insert((w.len as usize, Vec::new())); }
        }
        for (k, p) in &cmd_curve {
            if p.base == 0 { continue; }
            let m = match (k, p.page) {
                (_, 2..) => continue,
                (place::Kind::Filt, 1) => &mut filt2_w,
                (_, 1) => continue,
                (place::Kind::Pulse, _) => &mut pulse_w,
                (place::Kind::Vib, _) => &mut vib_w,
                (place::Kind::Filt, _) => &mut filt_w,
                (place::Kind::Arp, _) => &mut arp_w,
            };
            m.entry(p.base as usize).or_insert((p.len as usize, Vec::new()));
        }
        // the ARP command's marker at the arp pool's head, which no program owns
        if arp_cmd_any {
            arp_w.entry(1).or_insert((1, Vec::new()));
        }
        let by = |m: BTreeMap<usize, (usize, Vec<u8>)>| -> Vec<CapPlace> {
            m.into_iter().map(|(base, (len, mut instrs))| {
                instrs.sort();
                instrs.dedup();
                CapPlace { base, len, instrs, ..Default::default() }
            }).collect()
        };
        // what no instrument owns, by where the song plays it
        let uses_of = |u: &[Vec<CapUse>], k: usize| u.get(k).cloned().unwrap_or_default();
        let seq_by: Vec<CapPlace> = (0..seqs.len())
            .map(|k| CapPlace { base: k + 1, len: 1, bytes: seqs[k].len(), uses: uses_of(&seq_uses, k), ..Default::default() })
            .collect();
        let cmd_by: Vec<CapPlace> = (0..cmd_rows.len())
            .map(|k| CapPlace { base: k + 1, len: 1, uses: uses_of(&cmd_uses, k), ..Default::default() })
            .collect();
        // a swing slot is four bytes, the first the song's own tempo, and its users are the TEMPO and
        // SWING rows naming its offset
        let swing_by: Vec<CapPlace> = swing_at.iter().map(|&(_, (off, _))| {
            let mut uses: Vec<CapUse> = (0..cmd_rows.len())
                .filter(|&k| matches!(cmd_rows[k].op, 1 | 6) && cmd_rows[k].p1 as usize == off)
                .flat_map(|k| uses_of(&cmd_uses, k))
                .collect();
            uses.sort_by_key(|u| (u.tick, u.voice));
            CapPlace { base: off + 1, len: 4, uses, ..Default::default() }
        }).collect();
        let t = |name, used, cap, unit, by| CapTable { name, used, cap, unit, soft: false, by };
        let mut tables = vec![
            t("sequences", seqs.len(), CAP_SEQS, "sequences", seq_by),
            t("commands", cmd_rows.len(), cmd_cap, "rows", cmd_by),
            t("orderlist", ols.iter().map(|o| o.len()).max().unwrap_or(0), CAP_OL, "bytes",
              (0..3).map(|v| CapPlace { base: v, len: ols[v].len(), uses: ol_uses[v].clone(), ..Default::default() }).collect()),
            t("wave", wt_l.len(), CAP_POOL, "rows", by(wave_w)),
            t("pulse", pulse_pool.len(), CAP_POOL, "bytes", by(pulse_w)),
            t("vib", vib_pool.len(), CAP_POOL, "bytes", by(vib_w)),
            t("filt", filt_pool.len(), CAP_POOL, "bytes", by(filt_w)),
            t("arp", arp_pool.len(), CAP_ARP, "bytes", by(arp_w)),
            t("swing", swing_tabs.len(), CAP_SWING, "bytes", swing_by),
        ];
        // The second pages are a table each only where a song has one: page 2 of the vibrato pool
        // (GLIDE_FUSED2) and page 1 of the cutoff pool (FILT_PAGES) have their own 255. The fused
        // glides that fill the vibrato's are placed apart from every record and command, so that
        // page has no composition.
        if vib_pool2.len() > 0 { tables.push(t("vib page 2", vib_pool2.len(), CAP_POOL, "bytes", Vec::new())); }
        if filt_pool2.len() > 0 { tables.push(t("filt page 2", filt_pool2.len(), CAP_POOL, "bytes", by(filt2_w))); }
        tables.push(CapTable { name: "records", used: recs.len(), cap: CAP_RECS, unit: "records", soft: true, by: Vec::new() });
        Caps { tables }
    };
    *caps_out = Some(caps.clone());
    if seqs.len() > CAP_SEQS {
        return Err(format!("{} sequences > {CAP_SEQS}", seqs.len()));
    }
    if cmd_rows.len() > cmd_cap {
        return Err(format!("{} command rows > {}", cmd_rows.len(), cmd_cap));
    }
    if o.cut_step > 1 {
        notes.push(format!("cutoff rows quantized to a step of {} so the song's commands fit the 64-row table ({} rows)", o.cut_step, cmd_rows.len()));
    }
    for v in 0..3 {
        if ols[v].len() > CAP_OL {
            return Err(format!("orderlist {v} is {} bytes", ols[v].len()));
        }
    }
    for (name, n, log) in [("wave", wt_l.len(), None), ("pulse", pulse_pool.len(), Some(&pulse_pool.log)),
                           ("vib", vib_pool.len(), Some(&vib_pool.log)), ("filt", filt_pool.len(), Some(&filt_pool.log)),
                           ("arp", arp_pool.len(), Some(&arp_pool.log))] {
        if n > CAP_POOL {
            // the refusal names the pool's composition: every distinct placement's length, in
            // order, so the cap is a number somebody can act on. The merged wave table keeps no
            // log, so its composition comes off the placement map, in the same placement order,
            // and every table says the same kind of thing.
            //
            // Then the row that crossed the cap, and whose it is. A composer meeting a cap has to
            // know which instrument to shorten, and a total names nobody; `caps` is in placement
            // order, so the first row past 255 falls inside exactly one placement.
            let comp = match log {
                Some(l) => format!("; {} placements: {}", l.len(),
                                   l.iter().map(|(_, len)| len.to_string()).collect::<Vec<_>>().join(" ")),
                None => caps.get(name).map(|t| format!("; {} placements: {}", t.by.len(),
                                   t.by.iter().map(|p| p.len.to_string()).collect::<Vec<_>>().join(" "))).unwrap_or_default(),
            };
            let who = caps.get(name).and_then(|t| t.at(CAP_POOL + 1)).map(|p| {
                let owner = match p.instrs.as_slice() {
                    [] => "a program placed by a command, which no instrument owns".to_string(),
                    [i] => format!("instrument {i:02X}"),
                    xs => format!("instruments {} (one shared program)", xs.iter().map(|i| format!("{i:02X}")).collect::<Vec<_>>().join(", ")),
                };
                format!("; the row over the cap is {} of {}-{}, {}", CAP_POOL + 1, p.base, p.base + p.len - 1, owner)
            }).unwrap_or_default();
            return Err(format!("{name} table is {n} rows/bytes (1-based cursor caps at {CAP_POOL}){comp}{who}"));
        }
    }
    if swing_tabs.len() > CAP_SWING {
        return Err("swing tables exceed one page".into());
    }
    // GLIDE_DEFAULT: the ins_glide column (interning any default rate the streams did not)
    if !glide_default.is_empty() {
        let col: Vec<u8> = rec_in_order
            .iter()
            .map(|k| if glide_default.contains(&k.ins) { spd_index(&mut spd_l, &mut spd_r, &mut spd_at, (0, s.instr_glide[k.ins as usize])) as u8 } else { 0 })
            .collect();
        cols.glide = Some(col);
    }
    // A command row names its speed entries in a byte, and every pitch-bend line adds two.
    if spd_l.len() > CAP_SPD {
        return Err(format!("{} speed-table entries: more than the {CAP_SPD} a command's byte can name", spd_l.len()));
    }
    // The vibrato stick's two rows (`Opts::live_vib`), after the table checks: no step names them,
    // so the caps describe the song alone, and a preset the packer would refuse, or a table with no
    // room, leaves them out rather than the song's own image. The Vibrato they bind can still
    // refuse a song (fused glides on the vibrato pool's second page); the preview then builds
    // without them (`sidcore::stick_fits`).
    let live_rows = match o.live_vib {
        Some([p1, p2]) if cmd_rows.len() + 2 <= CAP_CMD_ESC => cmd_row(&mut cmd_rows, &mut cmd_index, &mut vib_pool, &mut swing_tabs, &mut swing_at, &mut spd_l, &mut spd_r, &mut spd_at, &mut pulse_pool, &mut filt_pool, &mut filt_pool2, &rp_base, &mut notes, &mut cmd_curve, crate::cmds::VIBSET, p1, p2)
            .and_then(|vib| Ok((vib, cmd_row(&mut cmd_rows, &mut cmd_index, &mut vib_pool, &mut swing_tabs, &mut swing_at, &mut spd_l, &mut spd_r, &mut spd_at, &mut pulse_pool, &mut filt_pool, &mut filt_pool2, &rp_base, &mut notes, &mut cmd_curve, crate::cmds::FX, 0, 0)?)))
            .ok()
            .map(|(vib, back)| (vib as u8, back as u8)),
        _ => None,
    };

    // The editor's live arpeggios (`Opts::live_arp`), as the stick's rows: after the table checks, so
    // the caps describe the song alone, and a pool or a command table with no room leaves them out.
    // A region a voice -- LIVE_ARP_CELLS cells and the loop back to its first -- placed as its own,
    // since the host rewrites it, and a row a voice entering it, p1 its first cell, p2 the speed the
    // host pokes in at a strike.
    let live_arp = match o.live_arp {
        true if arp_pool.len() + 3 * (LIVE_ARP_CELLS + 2) <= CAP_ARP && cmd_rows.len() + 3 <= CAP_CMD_ESC => {
            let mut out = [(0u8, 0u8); 3];
            for slot in &mut out {
                let mut body = vec![0u8; LIVE_ARP_CELLS + 2];
                body[LIVE_ARP_CELLS] = 0x7f;
                let base = arp_pool.place_own(&body, Some(LIVE_ARP_CELLS + 1));
                cmd_rows.push(CmdRow { op: 33, p1: base as u32, p2: 0 });
                *slot = (cmd_rows.len() as u8, base as u8);
            }
            Some(out)
        }
        _ => None,
    };

    // ---- the report
    let ncols = 10 + if cols.glide.is_some() { 1 } else { 0 } + if cols.fpg.is_some() { 1 } else { 0 } + if cols.vdepth.is_some() { 1 } else { 0 };
    let sizes = Sizes {
        wave_rows: wt_l.len(), pulse: pulse_pool.len(), vib: vib_pool.len(), filt: filt_pool.len(),
        arp: arp_pool.len(), spd: spd_l.len(),
        instr: cols.ad.len(), cmd_rows: cmd_rows.len(), seqs: seqs.len(), seq_bytes: seqs.iter().map(|x| x.len()).sum(),
        ol: ols.iter().map(|x| x.len()).sum(), swing: swing_tabs.len(), total: 0,
    };
    let vib2 = if vib_pool2.len() > 0 { 256 - sizes.vib + vib_pool2.len() } else { 0 };   // the padding to the page + the second page
    let filt2 = if filt_pool2.len() > 0 { 256 - sizes.filt + filt_pool2.len() } else { 0 };
    let total = sizes.wave_rows * 2 + sizes.pulse + sizes.vib + vib2 + sizes.filt + filt2 + sizes.spd * 2 + sizes.instr * ncols
        + sizes.cmd_rows * 5 + sizes.seqs * 2 + sizes.seq_bytes + sizes.ol + sizes.swing;
    let sizes = Sizes { total, ..sizes };
    let cnt = |k: &str| counts.get(k).copied().unwrap_or(0);
    let mut r = String::new();
    let _ = writeln!(r, "{} -> gt-skeleton format (vibpark={})", o.song_name, if park_stop { "stop" } else { "loop" });
    let _ = writeln!(r, "  g={} firstnohr={} records={} (filter variants {}, pulse Set prepended {}, pulse Set synthesised for a table-less instrument {}, clamped fixed rows {}, raw $e0-$ff wave rows folded {})",
                     g, firstnohr, sizes.instr, filter_variants, pulse_prepend, pulse_synth + pulse_hold, clamped, wave_fold);
    let _ = writeln!(r, "  sizes: wave rows {}/255, pulse {}/255 B, vib {}/255 B, cutoff {}/255 B, speed {}, swing {}/256 B,{}", sizes.wave_rows, sizes.pulse, sizes.vib, sizes.filt, sizes.spd, sizes.swing,
                     format!("{}{}",
                             if vib_pool2.len() > 0 { format!(" vibrato second page {}/255 B (+{} B padding),", vib_pool2.len(), 256 - sizes.vib) } else { String::new() },
                             if filt_pool2.len() > 0 { format!(" cutoff second page {}/255 B (+{} B padding),", filt_pool2.len(), 256 - sizes.filt) } else { String::new() }));
    let _ = writeln!(r, "         instrument columns {} B ({} records/64 x {}), commands {}/64 rows (x5 B), {}/254 sequences / {} B, orderlists {} B (per voice {}, cap 255)",
                     sizes.instr * ncols, sizes.instr, ncols, sizes.cmd_rows, sizes.seqs, sizes.seq_bytes, sizes.ol,
                     ols.iter().map(|x| x.len().to_string()).collect::<Vec<_>>().join("/"));
    let _ = writeln!(r, "         TOTAL {} B", sizes.total);
    let _ = writeln!(r, "  stream: {} events, {} duration bytes, {} glides ({} at the instrument default, $b1), {} automation lane events merged ({} as inserted hold events, {} two-command events chained as two prefixes (CMD2), {} globals rerouted off voice 0)",
                     cnt("events"), cnt("dur_bytes"), cnt("glide"), cnt("glide_default"), cnt("auto_merged"), cnt("auto_hold_event"), cnt("chain"), rerouted);
    let _ = writeln!(r, "  orderlist loop entry {} at byte {} (tunerestart {}; the target skips a redundant transpose pair on {} voice(s))",
                     pylist(&loop_entry), pylist(&loop_at_byte), p.tunerestart, cnt("loop_skips_pair"));
    let _ = writeln!(r, "  command folding {}: {} note steps folded ({} commands) into {} instrument variants, {} foldable steps left as commands (the 64-record cap); records {}/64, command rows {}/64",
                     if o.fold { "ON" } else { "off" }, fold_notes, cnt("folded"), fold_variants, fold_left, sizes.instr, sizes.cmd_rows);
    if cnt("cmd_esc") > 0 {
        let _ = writeln!(r, "  command escape ON: {} rows past the 64 direct ones ($bf nn), {} escaped prefixes in the streams", sizes.cmd_rows - 64, cnt("cmd_esc"));
    }
    let _ = writeln!(r, "  clip-boundary stagger {}: {} boundaries moved{}", if o.clipstagger { "ON" } else { "off" }, clip_moves.len(),
                     if clip_moves.is_empty() { String::new() } else { format!(" (ticks {})", clip_moves.iter().map(|m| m.0.to_string()).collect::<Vec<_>>().join(" ")) });
    let _ = writeln!(r, "  three-boundary ticks {} (all three voices resolve a sequence boundary), of which three notes init {}, of which carrying commands {}{} (the shape the clip-boundary stagger is for)",
                     tri.len(), tri_notes.len(), tri_cmds.len(), match tri_worst { Some((n, t)) if !tri_cmds.is_empty() => format!(" (worst {n} commands at tick {t})"), _ => String::new() });
    let distinct_ticks: Vec<u32> = tick_lens.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    let _ = writeln!(r, "  tick lengths {} -> g {}, per-voice g {} ({}) (gvoice: one record per instrument, OWNER compare)",
                     pylist(&distinct_ticks), g, pylist(&g_voice), if o.gstagger { "the 2/3/4 stagger, --gstagger" } else { "flat, the default" });
    let hr_park = window == HrWindow::Stopped;
    let _ = writeln!(r, "  axes: HR_{}, accent {} prefixes, {} clips baked at a nonzero transpose ({} placements hold a $40 step), armed pulse {} / cutoff {} of {} records",
                     if hr_park { "PARK" } else { "RUN" }, cnt("accent"), cnt("baked_clip"), cnt("optout_clip"),
                     cols.pulse.iter().filter(|&&x| x != 0).count(), cols.filt.iter().filter(|&&x| x != 0).count(), cols.ad.len());
    let seed_name = match o.cutoff_seed {
        CutoffSeed::Head => "head".to_string(),
        CutoffSeed::Fold => "fold".to_string(),
        CutoffSeed::Hold => "hold".to_string(),
        CutoffSeed::None => "none".to_string(),
        CutoffSeed::Auto => if p.cutoff_seed == 4 { "none (the song's setting)".to_string() } else if p.cutoff_seed == 3 { "hold (the song's setting)".to_string() } else if p.cutoff_seed == 2 { "fold (the song's setting)".to_string() } else if p.cutoff_seed == 1 { "head (the song's setting)".to_string() }
                            else if matches!(family, Family::Gt | Family::Sw) { "none (GoatTracker's form: row 0 on the seize frame from the running cutoff)".to_string() } else { "head (FV0's own row on the seize frame)".to_string() },
    };
    let _ = writeln!(r, "  rules {}: compat axes (VIB_OFFSET + RT_SKIP 0, ramp curves from the second sample) {}, SID write order {}, CMD_FILTER (sticky routing) {}, cutoff seed {}",
                     family.name(), if compat_on { "ON" } else { "off" }, ["", "Cadaver", "ADSR_SF2", "GATE_FIRST"][write_order as usize], if filter_axis { "ON" } else { "off" }, seed_name);
    if fuse_tick.is_some() {
        let _ = writeln!(r, "  GLIDE_FUSED: {} glides fused into the vibrato curve{}, {} spilled to the chain (fused.txt names them); vibrato pool {}/255 B",
                         fused_any, if cnt("glide_fused2") > 0 { format!(" ({} on the second page)", cnt("glide_fused2")) } else { String::new() },  fused_log.iter().filter(|l| l.starts_with("SPILLED")).count(), vib_pool.len());
    }
    let _ = writeln!(r, "  axes: WAVE_ACC {} ({} of {} used instruments accumulate, {} more with nothing to accumulate, {} record(s) needed a cycle unrolled), {} record(s) play a vibrato curve their generator wrote",
                     if acc_row { format!("ON, accumulating from row {} (WAVE_ACC_ROW)", plain_len + 1) } else if wave_acc { "ON".into() } else { "off".into() },
                     accumulating.len(), used.len(),
                     used.iter().filter(|&&i| !lacc_on_of(i)).count() - accumulating.len(), unrolled, gen_vib);
    for m in &notes {
        let _ = writeln!(r, "  NOTE {m}");
    }
    let fused = fuse_tick.map(|ft| {
        let mut f = String::new();
        let spilled = fused_log.iter().filter(|l| l.starts_with("SPILLED")).count();
        let _ = writeln!(f, "# GLIDE_FUSED on {}: tick {} frames; {} fused, {} spilled to the chain; vibrato pool {}/255 B", o.song_name, ft, fused_any, spilled, vib_pool.len());
        for l in &fused_log {
            let _ = writeln!(f, "{l}");
        }
        f
    });

    // FILT_LAST, the composer's: on by default for a SidFactory2 song, a toggle of its own in
    // Settings, and off under low rastertime. The song's `params.filt_last` binds under the CLI's
    // `auto`: 0 = the origin's default -- driver 11's order for a SidFactory2 song, GoatTracker's
    // for every other -- 1 = on, 2 = off. Low rastertime wins over an explicit `on`, with the other
    // rules it unbinds, and the one-frame cutoff lag comes back with it, which is the trade that
    // setting states. A song with no filter program never binds it either way: the code path costs
    // cycles every frame and there is nothing for it to move. Read twice -- by the axis below and
    // by the settings report, which is built after `axes` moves.
    let filt_last = {
        let want = match o.filt_last {
            FiltLast::On => true,
            FiltLast::Off => false,
            FiltLast::Auto => match p.filt_last {
                1 => true,
                2 => false,
                _ => family == Family::Sf2,
            },
        };
        want && !o.low_raster
            && (cols.filt.iter().any(|&x| x != 0) || cmd_rows.iter().any(|r| r.op == 19)
                || o.filt_after && (ins_route || cmd_rows.iter().any(|r| matches!(r.op, 2 | 3 | 12 | 21 | 32))))
    };
    let fx_vib =vib_sf2 || cols.fx.iter().any(|&x| x == 1 || x == 4) || cmd_rows.iter().any(|r| r.op == 23);
    // Vibrato centring: 1 off, 2 on, 0 the origin's default -- off for a
    // GoatTracker import, whose odd legs swing one step low, on for every other song. Bound only
    // beside a Vibrato, so a song without one keeps its image
    let vib_centre = fx_vib && vib_centre_on(p.vib_centre, family);
    let fx_cvib = cols.fx.iter().any(|&x| x == 5) || cmd_rows.iter().any(|r| r.op == 13) || fused_any != 0;
    let filter_on = cols.filt.iter().any(|&x| x != 0) || cmd_rows.iter().any(|r| r.op == 19);
    // Multispeed's Instruments mode: the voices' rates decide the calls a frame and which voices
    // a pass steps. The cutoff program steps with the voice that seized it, so it needs MS_FILT
    // only where a voice that can seize it is faster than 1x: the owner voice, or any voice under
    // a rule that lets any seize, or where a re-point command (op 19) seizes from any.
    // The lanes' own rates count over the walkers each record can run: its own programs, or a
    // command that starts one -- op 17 the wave table, 18 the pulse, 19 the cutoff, 13 the
    // Vibrato curve, 28-31 the arpeggio. And the pulse of any record, since a note whose record has no
    // pulse program leaves the one running before it running (`.nopulse`), at its own rate.
    let msr: Vec<MsRec> = if p.multispeed_mode == 1 {
        if cols.ad.len() != order.len() {
            return Err(format!("{} records and {} record columns", order.len(), cols.ad.len()));
        }
        let by_cmd = |op: u8| cmd_rows.iter().any(|r| r.op == op);
        let (cw, cf, cv) = (by_cmd(17), by_cmd(19), by_cmd(13));
        let cp = by_cmd(18) || cols.pulse.iter().any(|&x| x != 0);
        let ca = (28..=31).any(by_cmd) || by_cmd(33);
        // the columns are in the image's record order, `recs` in the order before the sort by class
        order.iter().enumerate().map(|(k, &old)| MsRec {
            rates: s.instr_rates[recs[old].ins as usize],
            runs: [cols.wave[k] != 0 || cw, cols.pulse[k] != 0 || cp, cols.filt[k] != 0 || cf,
                   cols.fx[k] == 5 || cv, cols.arp.as_ref().is_some_and(|a| a[k] != 0) || ca],
        }).collect()
    } else {
        Vec::new()
    };
    let ms = match p.multispeed_mode {
        1 => ms_lanes(p.voice_rates, &msr)?,
        _ => MsLanes { calls: p.multispeed.max(1), tier: 1, ..Default::default() },
    };
    let (ms_calls, ms_voices, ms_sched) = (ms.calls, ms.voices, ms.sched.clone());
    let mulspeed = p.multispeed_mode == 1 && ms_calls > 1;
    let (ms_class, ms_lanes_on) = (mulspeed && ms.tier >= 2, mulspeed && ms.tier == 3);
    if mulspeed && fused_any != 0 {
        return Err("the fused glide rule can't share a song with the Instruments multispeed, which steps the vibrato curve at its \
                    voice's rate: pick the Chain glide rule, or the Whole player multispeed.".into());
    }
    let any_seizes = filter_law == 2 || filter_law == 3 || cmd_rows.iter().any(|r| r.op == 19);
    let filt_fast = (0..3).any(|v| p.voice_rates[v] > 1 && (any_seizes || v == owner))
        || msr.iter().any(|m| m.runs[2] && m.rates[2] > 1);
    let (ms_sched_on, ms_vib, ms_filt) = (mulspeed && !ms_sched.is_empty(), mulspeed && fx_cvib, mulspeed && filter_on && filt_fast);
    if ms_lanes_on {
        cols.rprof = Some(ms.rec.clone());
    } else if ms_class {
        cols.rc = Some(ms.rec.clone());
    }
    let axes = Axes3 {
        hr_park, goff_late, legato_stop, ndl: cnt("ndl") > 0, wave_acc, wave_acc_row: acc_row, compat: compat_on, adsr_sf2: adsr_on, gate_first, cmd2: chained != 0, cmd_filter: filter_axis,
        glide_fused: fused_any != 0, glide_fused2: vib_pool2.len() > 0, filt_pages: filt_pool2.len() > 0, glide_default: !glide_default.is_empty(),
        filter_any: filter_law == 2 || filter_law == 3,
        // Low rastertime unbinds these together and nothing else. Each is a rule this
        // player keeps in order to sound like the tracker the song came from, and each costs
        // cycles; a composer who needs the raster back gives up the fidelity they buy. The code
        // paths bound by the song's own data are deliberately not here.
        filt_row_routing: filter_law == 3 && !o.low_raster,
        pulse_skip_tick: matches!(family, Family::Gt | Family::Sw) && !compat_on && !o.low_raster && !pulse_run,
        pulse_skip_seq: o.low_raster && !compat_on,
        fx_on_fetch: family == Family::Gt && !compat_on && !o.low_raster,
        gate_tick: family == Family::Sf2 && !o.low_raster,
        gate_on_tick: family == Family::Sw && !o.low_raster,
        note_late: family == Family::Sw && !compat_on && !o.low_raster && (cnt("tie") > 0 || o.live_tie || cnt("glide") > 0),
        hr_pulse_hold: pulse_held,
        pulse_on_fetch: pulse_run,
        // the block has nothing to run after the calls unless the song has a filter program
        filt_last,
        voices_down,
        nohr_pulse_hold: pulse_held && (firstnohr < cols.ad.len() || arp_walk || nst.used & nst::HR_OFF != 0),
        arp_walk,
        vib_sf2,
        vib_centre,
        arp_sf2: cols.arp.is_some() && arp_first_short(p.arp_first, family),
        arp_sticky: arp_sticky && cmd_rows.iter().any(|r| (28..=31).contains(&r.op)),
        rt_skip0: fx_run && !compat_on,
        // a commanded Vibrato (op 23) waits the frame as a slide (op 16) does: both were CMD_FX rows
        fx_late: family == Family::Sf2 && !compat_on && !o.low_raster && cmd_rows.iter().any(|r| r.op == 16 || r.op == 23),
        filt_lo,
        // (a switch can turn it on for an instrument without, and a re-attack where it waits on one)
        hr: firstnohr > 0 || nst.used & nst::HR_ON != 0 || cols.cls.iter().flatten().any(|c| c & nst::HR_OFF == 0),
        nohr: firstnohr < firstlegato,
        legato_ins: firstlegato < cols.ad.len(),
        cmd_ops: {
            let mut ops: Vec<u8> = cmd_rows.iter().map(|r| r.op).collect::<BTreeSet<_>>().into_iter().collect();
            ops.sort();
            ops
        },
        glide: cnt("glide") > cnt("glide_fused") || cmd_rows.iter().any(|r| r.op == 16 && r.p1 == 3),
        tie: cnt("tie") > 0 || o.live_tie,
        accent: cnt("accent") > 0,
        keyon: cnt("keyon") > 0,
        transpose: cnt("transpose_pair") > 0,
        instr_esc: cnt("instr_esc") > 0,
        cmd_esc: cnt("cmd_esc") > 0,
        ins_route,
        ins_held: cnt("ins_held") > 0,
        swing: base_len > 1 || cmd_rows.iter().any(|r| r.op == 1 || r.op == 6),
        filter: filter_on,
        fx_cvib,
        fx_vib,
        fx_porta: cols.fx.iter().any(|&x| x == 2 || x == 6) || cmd_rows.iter().any(|r| r.op == 16 && (r.p1 == 2 || r.p1 == 6)),
        arp_tab: cols.arp.is_some(),
        calcspeed: spd_l.iter().enumerate().any(|(i, &l)| l & 0x80 != 0 && !tgt_at.values().any(|&t| t == i + 1)),
        fw_keep: cols.fw.iter().any(|&w| w >= 0xfe),
        buf_writes: o.buffered,
        buf_up: o.buffered && write_order != 2,
        buf_voice: o.buffered && o.buffer_voice,
        mulspeed,
        ms_sched: ms_sched_on,
        ms_vib,
        ms_filt,
        ms_class,
        ms_lanes: ms_lanes_on,
    };
    let (gate_rule, tie_rule) = ((axes.gate_tick, axes.gate_on_tick), axes.note_late);
    // fx 8/9 assemble only beside GT's instrument vibrato on the fetch-frame order
    // (player3.s's CMD_VSKIP condition), so a vibrato skip anywhere else would dispatch past fxtbl
    if cmd_rows.iter().any(|r| r.op == 22)
        && !(axes.fx_vib && axes.fx_on_fetch && !axes.vib_sf2 && !axes.compat && !axes.fx_late)
    {
        return Err("CMD_FX kind 8 (the vibrato skip) needs GT's instrument vibrato on the fetch-frame order: \
                    FX_VIB and FX_ON_FETCH, without VIB_SF2, VIB_OFFSET or FX_LATE".into());
    }
    // the Vibrato's recompute is fx 7, and so is a fused glide on the vibrato pool's second page
    // (player3.s's #error): no song carries both, and one that did would need a ninth effect
    if axes.glide_fused2 && axes.fx_vib {
        // GLIDE_FUSED2 and FX_VIB are both the player's fx 7
        return Err("the fused glide rule put this song's slides on the vibrato curves' second page (vib page 2, on the Capacity \
                    page), and slides there can't share a song with a Vibrato: pick the Chain glide rule, or remove the Vibratos."
            .into());
    }
    if filt_pool2.len() > 0 && cols.fpg.is_none() {
        // a CMD_RPT filter program may be the cutoff pool's only
        // page-2 user; the init's seize reads ins_fpg under FILT_PAGES, so the column exists
        cols.fpg = Some(vec![0u8; cols.ad.len()]);
    }
    // the settings report's count of the rows on each bend code path
    let bend_rows = (cmd_rows.iter().filter(|r| r.op == 25 || r.op == 26).count(), cmd_rows.iter().filter(|r| r.op == 24).count(),
                     cmd_rows.iter().filter(|r| r.op == 27).count());
    Ok(Packed {
        nst,
        acc_row: if acc_row { (plain_len + 1) as u8 } else { 0 },
        song_name: o.song_name.clone(),
        blob_addr: o.blob_addr,
        zp: o.zp,
        pad_trim: o.pad_trim,
        cmd_pad: o.cmd_pad,
        compact: o.compact,
        state_addr: o.state_addr,
        wt_l,
        wt_r: wt_r.iter().map(|&x| (x & 0xff) as u8).collect(),
        ptab: pulse_pool.out(),
        atab: arp_pool.out(),
        vtab: {
            let mut v = vib_pool.out();
            if vib_pool2.len() > 0 {
                v.resize(256, 0);                 // page 2 at vtab+256: the player's VTAB2
                v.extend(vib_pool2.out());
            }
            v
        },
        ftab: {
            let mut v = filt_pool.out();
            if filt_pool2.len() > 0 {
                v.resize(256, 0);                 // page 1 at ftab+256: the seize patches the walker's reads
                v.extend(filt_pool2.out());
            }
            v
        },
        spd_l,
        spd_r,
        bnp,
        bnl,
        cols,
        cmd_rows,
        swing_tabs,
        seqs,
        ols,
        freq_lo,
        freq_hi,
        freq_gen: o.freq_gen,
        gen_addr: o.gen_addr,
        hr_ad: (p.hr_adsr >> 8) as u8,
        hr_sr: (p.hr_adsr & 0xff) as u8,
        firstnohr: firstnohr as u8,
        firstlegato: firstlegato as u8,
        g: g as u8,
        g_voice,
        owner: (owner * 7) as u8,
        filter: p.filter,
        ftype: p.volume & 0xf0,
        vol: p.volume & 0x0f,
        swing0: base_off as u8,
        swing0_len: base_len as u8,
        axes,
        sizes,
        report: r,
        settings: {
            let mut t = String::new();
            let _ = writeln!(t, "origin {} ({})", p.origin, match p.origin { 1 => "CensorEd", 2 => "GoatTracker", 3 => "SID Factory II", 5 => "SIDbase", 6 => "SID-Wizard", _ => "unset: the presence rule" });
            let _ = writeln!(t, "rules {}", family.name());
            if mulspeed {
                let _ = writeln!(t, "multispeed {ms_calls} -> Instruments: the voices at {}x, {}x and {}x, the frame's first call the song's (MULSPEED){}{}{}{}",
                                 p.voice_rates[0], p.voice_rates[1], p.voice_rates[2],
                                 if ms_sched_on { ", a schedule of the voices' passes (MS_SCHED)" } else { "" },
                                 if ms_lanes_on { ", the instruments' own lane rates, a class a walker (MS_CLASS + MS_LANES)" }
                                 else if ms_class { ", the instruments' own rates, a class a note (MS_CLASS)" } else { "" },
                                 if ms_vib { ", the Vibrato curve on a pass (MS_VIB)" } else { "" },
                                 if ms_filt { ", the cutoff program with its voice (MS_FILT)" } else { "" });
            } else {
                let _ = writeln!(t, "multispeed {ms_calls}");
            }
            let _ = writeln!(t, "filter_law {} -> {}", p.filter_law, match filter_law { 2 => "any voice seizes (FILTER_ANY)", 3 => "GT: any voice seizes, the program's routing on its SETF rows (FILTER_ANY + FILT_ROW_ROUTING)", _ => "owner seize, sticky routing" });
            let _ = writeln!(t, "freq_table {} -> {}{}", p.freq_table, if p.freq_table == 1 { "SidFactory2 driver 11's table" } else { "GoatTracker's static table" },
                             if p.tuning != 0 { format!(", every note moved {:+} cents (tuning)", p.tuning) } else { String::new() });
            let _ = writeln!(t, "hr_window {} -> {}", p.hr_window, match window {
                HrWindow::Stopped => "stopped: control $08 and every program (HR_PARK)",
                HrWindow::PulseHeld if pulse_held => "running, the pulse held for the note (HR_PULSE_HOLD)",
                _ => "running: the gate off alone",
            });
            let _ = writeln!(t, "gate_tick {} -> {}", u8::from(gate_rule.0 || gate_rule.1), match gate_rule {
                (true, _) => "SidFactory2's rule: a gate-off and a key-on land on the frame after the tick (GATE_TICK)",
                (_, true) => "SID-Wizard's rule: a gate-off and a key-on land on the tick frame (GATE_ON_TICK)",
                _ => "the fetch frame (GT's gatetimer)",
            });
            if tie_rule {
                let _ = writeln!(t, "note_late 1 -> SID-Wizard's rule: a tie's or a slide's tick steps no program, the new pitch a frame later (NOTE_LATE)");
            }
            let _ = writeln!(t, "cutoff_seed {} -> {}", p.cutoff_seed, if cutoff_hold { "hold (SF2's frame: nothing on the seize frame)" } else if cutoff_none { "none (no head row: row 0 on the seize frame)" } else if cutoff_fold { "fold" } else { "head" });
            let _ = writeln!(t, "cutoff_bits {} -> {}", p.cutoff_bits, if filt_lo {
                "11: a filter curve's fraction reaches $d415 (FILT_LO)"
            } else if cutoff_bits_for(p, family) == 8 {
                "8: $d416 alone"
            } else if o.low_raster {
                "8: low rastertime"
            } else { "8: no filter curve has a fraction to publish" });
            let _ = writeln!(t, "filt_last {} -> {}{}", p.filt_last,
                if filt_last { "the filter block after the three calls (driver 11's order): a seize is walked on its own frame" } else { "the filter block first (GT's order): a seize is walked on the next frame" },
                match (p.filt_last, o.filt_last) {
                    (_, FiltLast::On) | (_, FiltLast::Off) => "  (the CLI's)",
                    (1, _) | (2, _) => "  (the song's setting)",
                    _ => "  (the origin's default)",
                });
            let _ = writeln!(t, "cut_start {} -> {}", p.cut_start,
                if cut_start { "a cutoff command on a restarting note's step is its Start, the program's jumps moved with it (CUT_START)" }
                else if p.cut_start != 0 && !matches!(seed, curve::Seed::Head | curve::Seed::Fold) { "off: the song's cutoff programs do not open on the instrument's Start" }
                else if p.cut_start != 0 { "on, and no cutoff command stands on a restarting note's step" }
                else { "off" });
            let _ = writeln!(t, "glide_law {} -> {}", p.glide_law, if glide_fused { "fused" } else { "chain" });
            let _ = writeln!(t, "pulse_fetch {} -> {}", p.pulse_fetch, if pulse_run { "run: the pulse steps on the fetch frame (PULSE_ON_FETCH)" } else { "skip" });
            let _ = writeln!(t, "arp_lane {} -> {}", p.arp_lane, if arp_on { "on: an instrument's arpeggio lane is packed (ARP_TAB when one has a program)" } else { "off: arpeggio lanes are kept and not packed" });
            let _ = writeln!(t, "arp_first {} -> {}", p.arp_first, if arp_short { "a frame shorter: the first arpeggio row lasts its speed in frames (ARP_SF2)" } else { "as long as the rest: the first arpeggio row lasts its speed + 1, as the lane shows it" });
            let _ = writeln!(t, "arp_sticky {} -> {}", p.arp_sticky, if arp_sticky { "on: an ARP is the voice's until the next ARP (ARP_STICKY where one plays)" } else { "off: an ARP is the sounding note's" });
            let _ = writeln!(t, "fx_tick0 {} -> {}", p.fx_tick0, if fx_run || compat_on { "run: the effect steps on tick 0 (RT_SKIP 0)" } else { "skip" });
            let _ = writeln!(t, "vib_centre {} -> {}", p.vib_centre, if vib_centre { "on: an odd vibrato leg takes a half step first (VIB_CENTRE)" } else if fx_vib { "off: an odd leg swings one step low" } else { "no Vibrato in the song" });
            let _ = writeln!(t, "bend_rule {} -> {}", p.bend_rule, if p.pitch_layer == 1 {
                "frequency: Layered pitch has no pitch code path yet".into()
            } else if p.bend_rule == 1 {
                format!("pitch: {} command row(s) on the pitch code path (CMD_BENDP), {} on the frequency one", bend_rows.0, bend_rows.1)
            } else { "frequency: every bend line one rate a call".into() });
            let _ = writeln!(t, "pitch_layer {} -> {}", p.pitch_layer, if p.pitch_layer == 1 {
                format!("on: {} bend line row(s) ride on top (CMD_BENDL)", bend_rows.2)
            } else { "off: a bend line takes the voice's effect slot".into() });
            let _ = writeln!(t, "write_order {} -> {}{}", p.write_order,
                ["", "delay-bug safe (Cadaver's order)", "envelope first (ADSR_SF2)", "gate first (GATE_FIRST)"][write_order as usize],
                match (o.adsr, p.write_order) {
                    (Adsr::Auto, 1..=3) => "  (the song's setting)",
                    (Adsr::Auto, _) => "  (the origin's default)",
                    (Adsr::Song, _) => "  (the song's adsr_sf2)",
                    _ => "  (the CLI's)",
                });
            let _ = writeln!(t, "buffered_writes {} -> {}", p.buffered_writes, if !o.buffered {
                "off: each register is written where the player computes it"
            } else if o.buffer_voice {
                if write_order == 2 {
                    "on, per voice: each voice's seven registers in one block once its work is done, AD SR PW F CTL (BUF_WRITES, BUF_VOICE)"
                } else {
                    "on, per voice: each voice's seven registers in one block once its work is done, CTL F PW AD SR (BUF_WRITES, BUF_VOICE, BUF_UP)"
                }
            } else if write_order == 2 {
                "on: the call copies the last call's 25 registers to the chip first, $d418 down to $d400 (BUF_WRITES)"
            } else {
                "on: the call copies the last call's 25 registers to the chip first, $d400 up to $d418 (BUF_WRITES, BUF_UP)"
            });
            let _ = writeln!(t, "instr_gt authored {}, instr_fw authored {}", s.instr_gt.iter().filter(|&&g| g != 0).count(), s.instr_fw.iter().filter(|&&w| w != 0).count());
            let _ = writeln!(t, "pulse: {} record(s) with no seed and no program (the width persists)", pulse_none);
            t
        },
        multi: ms_calls,
        ms_voices,
        ms_sched: if mulspeed { ms_sched } else { Vec::new() },
        ms_cls: if ms_class { ms.cls } else { Vec::new() },
        ms_vcls: ms.vcls,
        ms_prof: if ms_lanes_on { ms.prof } else { Vec::new() },
        records,
        fused,
        places: place::PlaceMap { recs: places, cmd_wave, cmd_curve },
        placed,
        caps,
        bend_spans,
        bend_lines: lines,
        fused_slides,
        live_rows,
        live_arp,
        start_rows,
        start_phase,
        start_state: o.start_state.clone(),
        start_lead,
        start_held: o.start_held,
        shortest_tick: lmin,
        ndl_room,
        cut_wraps,
    })
}

