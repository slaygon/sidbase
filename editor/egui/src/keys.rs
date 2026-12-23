//! The Input tab: every action a key or a MIDI binding sets off, under the heading it belongs to,
//! with the keys it takes and what MIDI is bound to it, and a Listen on each row that records the
//! next key pressed, or the next MIDI key or control moved, as the row's own.
//!
//! Keys are read through `hit`, `hit_once` and `take`, against the bindings kept here: the
//! defaults in `SECTIONS`, with what the composer changed over them, kept in `sidbase/keys.txt`
//! beside midi.txt. Four keys do not move: Ctrl+C, Ctrl+X and Ctrl+V are the system's, and reach
//! the editor as its clipboard's events rather than as keys -- MIDI binds copy, cut and paste as it
//! binds the rest. Esc backing out of a popup, a drag, a field or a Listen stays Esc, as egui's own
//! widgets do, and so does the Esc that closes the tab, which a Listen could not record. Retro's hex
//! digits are typing.
//!
//! A MIDI binding sets off a key's action through the same reads (`fire`): the step lands where the
//! key would have, so a controller's button for Delete deletes what the keys would.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};

use eframe::egui;
use egui::{Color32, Key as K, Rect};
use egui_daw::{IconButton, Mods, Palette};

use super::{pal, MidiSrc, MidiTarget as T, Msg, MIDI_LEARN_COL};

/// The modifiers held with a key: Ctrl (the Command key on a Mac, as egui reads it), Shift and Alt,
/// and on a Mac its Control key (`CONTROL`).
pub const CTRL: u8 = 1;
pub const SHIFT: u8 = 2;
pub const ALT: u8 = 4;
/// No modifier: the key read by its place on a US keyboard, whatever the layout in use types there --
/// a note key's sign, or its letter's place where the layout puts a sign there (AZERTY's comma).
pub const PLACE: u8 = 8;
/// A Mac's Control key, which egui reads apart from its Command key. Elsewhere egui reads the Ctrl
/// key as Ctrl, so no key holds this one.
pub const CONTROL: u8 = 16;

// A Mac names the modifiers by the signs on its menus.
const MAC: bool = cfg!(target_os = "macos");

/// A key and the modifiers held with it, read by what the key types -- a letter wherever the layout
/// has it, so Ctrl+Z stays on the Z, and Retro's gate off on whichever key prints "-" -- or, flagged
/// PLACE, by its place, as the note keys' signs are: a piano is laid out by place, as GoatTracker
/// reads its own. Drawn as the keyboard in use prints the key (`keycaps`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Chord {
    pub key: K,
    pub mods: u8,
}

const fn k(key: K) -> Chord {
    Chord { key, mods: 0 }
}
const fn ctrl(key: K) -> Chord {
    Chord { key, mods: CTRL }
}
const fn shift(key: K) -> Chord {
    Chord { key, mods: SHIFT }
}
const fn alt(key: K) -> Chord {
    Chord { key, mods: ALT }
}
const fn ctrl_shift(key: K) -> Chord {
    Chord { key, mods: CTRL | SHIFT }
}
const fn place(key: K) -> Chord {
    Chord { key, mods: PLACE }
}

/// Where an action's keys are read, as bits: two actions may share a key only where they are never
/// read in the same place.
pub const TL: u8 = 1; // the DAW view, the keys with the timeline
pub const CLIP: u8 = 2; // the DAW view, the keys with the clip editor
pub const INSTR: u8 = 4; // the DAW view, the keys with the instrument editor
pub const RETRO: u8 = 8;
pub const DAW: u8 = TL | CLIP | INSTR;
pub const ALL: u8 = DAW | RETRO;

/// What a row takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Takes {
    Both,
    /// a value over the control's range, which only a MIDI knob, fader or wheel has
    Midi,
    /// the note keys: a MIDI keyboard's keys play notes already
    Keys,
    /// MIDI, beside the system's own key for it, which does not move
    Fixed(Chord),
}

pub struct Act {
    pub t: T,
    /// its name in keys.txt and midi.txt
    pub name: &'static str,
    /// as the surface says it; the Input tab starts it with a capital
    pub label: &'static str,
    pub keys: &'static [Chord],
    pub at: u8,
    pub takes: Takes,
}

pub struct Section {
    pub title: &'static str,
    pub acts: &'static [Act],
}

const fn a(t: T, name: &'static str, label: &'static str, keys: &'static [Chord], at: u8) -> Act {
    Act { t, name, label, keys, at, takes: Takes::Both }
}
const fn midi(t: T, name: &'static str, label: &'static str) -> Act {
    Act { t, name, label, keys: &[], at: ALL, takes: Takes::Midi }
}
const fn fixed(t: T, name: &'static str, label: &'static str, c: Chord) -> Act {
    Act { t, name, label, keys: &[], at: ALL, takes: Takes::Fixed(c) }
}
const fn note(n: u8, name: &'static str, label: &'static str, keys: &'static [Chord]) -> Act {
    Act { t: T::Note(n), name, label, keys, at: ALL, takes: Takes::Keys }
}

/// Every row of the Input tab, in its order. The names are what the files keep, so they never
/// change; the MIDI targets' are midi.txt's from before there was a tab.
pub static SECTIONS: &[Section] = &[
    Section { title: "Transport", acts: &[
        a(T::Play, "play", "Play / Pause", &[k(K::Space), k(K::F2)], ALL),
        a(T::PlayTop, "play_top", "play from the top", &[k(K::F1)], ALL),
        a(T::PlayClip, "play_clip", "play the clip, round and round", &[k(K::F3)], ALL),
        a(T::PlayRange, "play_range", "play the record range, round and round", &[shift(K::F3)], ALL),
        a(T::Stop, "stop", "Stop", &[], ALL),
        a(T::ToStart, "to_start", "Rewind to start", &[], ALL),
        a(T::ClipBack, "clip_back", "to the clip's start, or the one before", &[ctrl(K::ArrowLeft)], TL | CLIP),
        a(T::ClipNext, "clip_next", "to the clip's end, or the one after", &[ctrl(K::ArrowRight)], TL | CLIP),
        a(T::LoopStart, "loop_start", "to the locator start point", &[ctrl(K::ArrowUp)], TL | CLIP),
        a(T::LoopEnd, "loop_end", "to the locator end point", &[ctrl(K::ArrowDown)], TL | CLIP),
        a(T::MarkerPrev, "marker_prev", "to the marker before", &[], ALL),
        a(T::MarkerNext, "marker_next", "to the marker after", &[], ALL),
        a(T::Marker(0), "marker_1", "to marker 1", &[], ALL),
        a(T::Marker(1), "marker_2", "to marker 2", &[], ALL),
        a(T::Marker(2), "marker_3", "to marker 3", &[], ALL),
        a(T::Marker(3), "marker_4", "to marker 4", &[], ALL),
        a(T::Marker(4), "marker_5", "to marker 5", &[], ALL),
        a(T::Marker(5), "marker_6", "to marker 6", &[], ALL),
        a(T::Marker(6), "marker_7", "to marker 7", &[], ALL),
        a(T::Marker(7), "marker_8", "to marker 8", &[], ALL),
        a(T::Marker(8), "marker_9", "to marker 9", &[], ALL),
        a(T::Record, "record", "Record", &[], ALL),
        a(T::Metronome, "metronome", "Metronome", &[], ALL),
        a(T::Loop, "loop", "Loop", &[], ALL),
        a(T::Chase, "chase", "Chase notes", &[], ALL),
        a(T::SetStart, "set_start", "Set locator start point", &[], ALL),
        a(T::SetLoop, "set_loop", "Set locator loop point", &[], ALL),
        a(T::SetEnd, "set_end", "Set locator end point", &[], ALL),
        a(T::RangeStart, "rec_start", "Record range start", &[], ALL),
        a(T::RangeEnd, "rec_end", "Record range end", &[], ALL),
    ] },
    Section { title: "Play-along", acts: &[
        a(T::Arm(3), "arm", "arm the voice in focus", &[k(K::F4)], DAW),
        a(T::Arm(0), "arm_v1", "arm V1", &[shift(K::Num1)], DAW),
        a(T::Arm(1), "arm_v2", "arm V2", &[shift(K::Num2)], DAW),
        a(T::Arm(2), "arm_v3", "arm V3", &[shift(K::Num3)], DAW),
        a(T::OctDown, "oct_down", "octave down", &[k(K::F5)], ALL),
        a(T::OctUp, "oct_up", "octave up", &[k(K::F6)], ALL),
        a(T::InstrDown, "instr_down", "previous instrument", &[k(K::F7)], ALL),
        a(T::InstrUp, "instr_up", "next instrument", &[k(K::F8)], ALL),
        midi(T::Octave, "octave", "Oct"),
        midi(T::Instr, "instr", "Instr"),
        a(T::Legato(0), "legato_v1", "V1 legato", &[], ALL),
        a(T::Legato(1), "legato_v2", "V2 legato", &[], ALL),
        a(T::Legato(2), "legato_v3", "V3 legato", &[], ALL),
        a(T::Arp(0), "arp_v1", "V1 arpeggio", &[], ALL),
        a(T::Arp(1), "arp_v2", "V2 arpeggio", &[], ALL),
        a(T::Arp(2), "arp_v3", "V3 arpeggio", &[], ALL),
        midi(T::ArpSpeed(0), "arp_speed_v1", "V1 arpeggio speed"),
        midi(T::ArpSpeed(1), "arp_speed_v2", "V2 arpeggio speed"),
        midi(T::ArpSpeed(2), "arp_speed_v3", "V3 arpeggio speed"),
        a(T::RecArm(0), "rec_arm_v1", "V1 record-arm", &[], ALL),
        a(T::RecArm(1), "rec_arm_v2", "V2 record-arm", &[], ALL),
        a(T::RecArm(2), "rec_arm_v3", "V3 record-arm", &[], ALL),
        // note keys as they ship, so each acts once its note key section is switched off
        a(T::VoicesLegato, "voices_legato", "legato on the play-along voices", &[k(K::L)], ALL),
        a(T::VoicesRecArm, "voices_rec_arm", "record-arm the play-along voices", &[k(K::R)], ALL),
        a(T::VoicesMute, "voices_mute", "mute the play-along voices", &[k(K::M)], ALL),
        a(T::VoicesSolo, "voices_solo", "solo the play-along voices", &[k(K::S)], ALL),
    ] },
    Section { title: "Envelope", acts: &[
        midi(T::EnvAttack, "env_attack", "Envelope Attack"),
        midi(T::EnvDecay, "env_decay", "Envelope Decay"),
        midi(T::EnvSustain, "env_sustain", "Envelope Sustain"),
        midi(T::EnvRelease, "env_release", "Envelope Release"),
    ] },
    Section { title: "Vibrato", acts: &[
        midi(T::VibRate, "vib_rate", "Vibrato Rate"),
        midi(T::VibDepth, "vib_depth", "Vibrato Depth"),
        midi(T::VibDelay, "vib_delay", "Vibrato Delay"),
    ] },
    Section { title: "Edit", acts: &[
        a(T::Undo, "undo", "undo", &[ctrl(K::Z)], ALL),
        a(T::Redo, "redo", "redo", &[ctrl_shift(K::Z), ctrl(K::Y)], ALL),
        a(T::Flip, "flip", "flip to the step before and back", &[ctrl(K::B)], ALL),
        a(T::History, "history", "the history window", &[Chord { key: K::Z, mods: CTRL | ALT }], ALL),
        a(T::Preferences, "preferences", "Preferences", &[ctrl(K::P)], ALL),
        fixed(T::Copy, "copy", "copy", ctrl(K::C)),
        fixed(T::Cut, "cut", "cut", ctrl(K::X)),
        fixed(T::Paste, "paste", "paste", ctrl(K::V)),
        a(T::CopyWith, "copy_with", "copy clip+instr/tables", &[ctrl_shift(K::C)], TL),
        a(T::Delete, "delete", "delete what is selected", &[k(K::Delete), k(K::Backspace)], TL | CLIP | INSTR),
        a(T::SelectAll, "select_all", "select every clip, or every note of the clip", &[ctrl(K::A)], TL | CLIP),
        a(T::Duplicate, "duplicate", "duplicate clips or notes", &[ctrl(K::D)], TL | CLIP),
        a(T::DuplicateLinked, "duplicate_linked", "a linked copy of the selected clips after them", &[ctrl_shift(K::D)], TL),
        a(T::Anchor, "anchor", "anchor: Move automation lane entries with clips/notes", &[], DAW),
    ] },
    Section { title: "File", acts: &[
        a(T::New, "new", "new project", &[ctrl(K::N)], ALL),
        a(T::NewInstance, "new_instance", "new instance", &[ctrl_shift(K::N)], ALL),
        a(T::Open, "open", "open", &[ctrl(K::O)], ALL),
        a(T::Save, "save", "save", &[ctrl(K::S)], ALL),
        a(T::SaveAs, "save_as", "save as", &[ctrl_shift(K::S)], ALL),
    ] },
    Section { title: "View", acts: &[
        a(T::Help, "help", "the help window", &[k(K::F12)], ALL),
        a(T::Lens, "lens", "the help lens", &[shift(K::F12)], ALL),
        a(T::FullScreen, "full_screen", "full screen", &[k(K::F11)], ALL),
        a(T::Fill, "fill", "the page fills the window", &[shift(K::F11)], DAW),
        a(T::TransportWindow, "transport_window", "detach the transport", &[], ALL),
        a(T::Inspector, "inspector", "the Inspector", &[ctrl(K::I)], ALL),
        // fixed, and read as a key: a Listen stops on Esc, so could not give it back
        Act { takes: Takes::Fixed(k(K::Escape)), ..a(T::Close, "close", "close the tab", &[k(K::Escape)], ALL) },
        a(T::Fit, "fit", "fit the whole song across", &[k(K::F)], DAW),
        a(T::FitRows, "fit_rows", "let the rows fill the room", &[shift(K::F)], DAW),
        a(T::Flash, "flash", "flash the open instrument's clips", &[k(K::F9)], DAW),
    ] },
    Section { title: "Pages", acts: &[
        a(T::Page(0), "page_1", "page 1", &[ctrl(K::Num1), k(K::F26)], ALL),
        a(T::Page(1), "page_2", "page 2", &[ctrl(K::Num2), k(K::F27)], ALL),
        a(T::Page(2), "page_3", "page 3", &[ctrl(K::Num3), k(K::F28)], ALL),
        a(T::Page(3), "page_4", "page 4", &[ctrl(K::Num4), k(K::F29)], ALL),
        a(T::Page(4), "page_5", "page 5", &[ctrl(K::Num5), k(K::F30)], ALL),
        a(T::Page(5), "page_6", "page 6", &[ctrl(K::Num6), k(K::F31)], ALL),
        a(T::Page(6), "page_7", "page 7", &[ctrl(K::Num7), k(K::F32)], ALL),
        a(T::Page(7), "page_8", "page 8", &[ctrl(K::Num8), k(K::F33)], ALL),
        a(T::Page(8), "page_9", "page 9", &[ctrl(K::Num9), k(K::F34)], ALL),
        a(T::Page(9), "page_10", "page 10", &[ctrl(K::Num0), k(K::F25)], ALL),
        a(T::Pages, "pages", "the shortcuts page", &[ctrl_shift(K::P)], ALL),
        a(T::PageBack, "page_back", "back a page", &[alt(K::ArrowLeft)], ALL),
        a(T::PageFwd, "page_fwd", "forward a page", &[alt(K::ArrowRight)], ALL),
    ] },
    Section { title: "Timeline", acts: &[
        a(T::TlLeft, "tl_left", "the clip before", &[k(K::ArrowLeft)], TL),
        a(T::TlRight, "tl_right", "the clip after", &[k(K::ArrowRight)], TL),
        a(T::TlUp, "tl_up", "the voice above", &[k(K::ArrowUp)], TL),
        a(T::TlDown, "tl_down", "the voice below", &[k(K::ArrowDown)], TL),
        a(T::TlAddLeft, "tl_add_left", "add the clip before", &[shift(K::ArrowLeft)], TL),
        a(T::TlAddRight, "tl_add_right", "add the clip after", &[shift(K::ArrowRight)], TL),
        a(T::TlAddUp, "tl_add_up", "add the voice above", &[shift(K::ArrowUp)], TL),
        a(T::TlAddDown, "tl_add_down", "add the voice below", &[shift(K::ArrowDown)], TL),
        a(T::OpenAt, "open_at", "open the clip at the playhead", &[ctrl(K::Enter)], TL | CLIP),
        a(T::OpenSel, "open_selected", "open the selected clip", &[k(K::Enter)], TL),
    ] },
    Section { title: "Clip editor", acts: &[
        a(T::NotesUp, "notes_up", "a semitone up", &[k(K::ArrowUp)], CLIP),
        a(T::NotesDown, "notes_down", "a semitone down", &[k(K::ArrowDown)], CLIP),
        a(T::NotesOctUp, "notes_oct_up", "an octave up", &[shift(K::ArrowUp)], CLIP),
        a(T::NotesOctDown, "notes_oct_down", "an octave down", &[shift(K::ArrowDown)], CLIP),
        a(T::NotesEarlier, "notes_earlier", "a step earlier", &[Chord { key: K::ArrowLeft, mods: ALT | SHIFT }], CLIP),
        a(T::NotesLater, "notes_later", "a step later", &[Chord { key: K::ArrowRight, mods: ALT | SHIFT }], CLIP),
        a(T::NotesPrev, "notes_prev", "the note before", &[k(K::ArrowLeft)], CLIP),
        a(T::NotesNext, "notes_next", "the note after", &[k(K::ArrowRight)], CLIP),
        a(T::NotesSelPrev, "notes_sel_prev", "select to the note before", &[shift(K::ArrowLeft)], CLIP),
        a(T::NotesSelNext, "notes_sel_next", "select to the note after", &[shift(K::ArrowRight)], CLIP),
        a(T::Tie, "tie", "tie to the note before", &[shift(K::T)], CLIP),
        a(T::Glide, "glide", "glide from the note before", &[shift(K::G)], CLIP),
        a(T::Quantize, "quantize", "put the notes on their steps", &[shift(K::Q)], CLIP),
        a(T::ClipHear, "clip_hear", "hear notes as they are drawn and moved", &[], CLIP),
        a(T::ClipFit, "clip_fit", "fit the whole clip across", &[], CLIP),
        a(T::ClipFitRows, "clip_fit_rows", "fit the clip's notes into the height", &[], CLIP),
        a(T::ClipZoomSel, "clip_zoom_sel", "zoom in on the notes selected", &[alt(K::Z)], CLIP),
        a(T::ClipShadows, "clip_shadows", "show the other voices' shadow notes", &[], CLIP),
        a(T::ClipArp, "clip_arp", "show the notes the arpeggios play", &[], CLIP),
        a(T::ClipDrums, "clip_drums", "show the percussive notes as diamonds", &[], CLIP),
        a(T::ClipFollow, "clip_follow", "follow playback in the clip editor", &[], CLIP),
        a(T::ClipVoiceUp, "clip_voice_up", "the clip on the voice above", &[alt(K::ArrowUp)], CLIP),
        a(T::ClipVoiceDown, "clip_voice_down", "the clip on the voice below", &[alt(K::ArrowDown)], CLIP),
    ] },
    Section { title: "Instrument editor", acts: &[
        a(T::InstrPrev, "instr_prev", "the instrument above", &[k(K::ArrowUp)], INSTR),
        a(T::InstrNext, "instr_next", "the instrument below", &[k(K::ArrowDown)], INSTR),
    ] },
    Section { title: "Tracker", acts: &[
        a(T::RowUp, "row_up", "a row up", &[k(K::ArrowUp)], RETRO),
        a(T::RowDown, "row_down", "a row down", &[k(K::ArrowDown)], RETRO),
        a(T::RowsUp, "rows_up", "four rows up", &[k(K::PageUp)], RETRO),
        a(T::RowsDown, "rows_down", "four rows down", &[k(K::PageDown)], RETRO),
        a(T::ColLeft, "col_left", "a column left", &[k(K::ArrowLeft), shift(K::Tab)], RETRO),
        a(T::ColRight, "col_right", "a column right", &[k(K::ArrowRight), k(K::Tab)], RETRO),
        a(T::ClipStart, "clip_start", "the clip's first row", &[k(K::Home)], RETRO),
        a(T::ClipEnd, "clip_end", "the clip's last row", &[k(K::End)], RETRO),
        a(T::SongStart, "song_start", "the song's first row", &[shift(K::Home)], RETRO),
        a(T::SongEnd, "song_end", "the song's last row", &[shift(K::End)], RETRO),
        a(T::SelUp, "sel_up", "select up", &[shift(K::ArrowUp)], RETRO),
        a(T::SelDown, "sel_down", "select down", &[shift(K::ArrowDown)], RETRO),
        a(T::SelLeft, "sel_left", "select left", &[shift(K::ArrowLeft)], RETRO),
        a(T::SelRight, "sel_right", "select right", &[shift(K::ArrowRight)], RETRO),
        a(T::RowIns, "row_ins", "insert a row", &[k(K::Insert)], RETRO),
        a(T::RowDel, "row_del", "delete a row", &[k(K::Delete)], RETRO),
        a(T::RowsIns, "rows_ins", "insert a row in both lanes", &[shift(K::Insert)], RETRO),
        a(T::RowsDel, "rows_del", "delete a row in both lanes", &[shift(K::Delete)], RETRO),
        a(T::Clear, "clear", "clear the cell or the block", &[k(K::Backspace)], RETRO),
        a(T::GateOff, "gate_off", "gate off, or a value down", &[k(K::Minus)], RETRO),
        a(T::GateOn, "gate_on", "gate on, or a value up", &[k(K::Plus)], RETRO),
        a(T::RetroTie, "retro_tie", "tie", &[shift(K::T)], RETRO),
        a(T::RetroGlide, "retro_glide", "glide", &[shift(K::G)], RETRO),
    ] },
    // The note keys: a QWERTY piano as they ship, two rows an octave apart, each reaching into the
    // next; the lower row's reach plays the upper row's first notes. Its signs by their place, so the
    // piano keeps its shape on every layout.
    Section { title: "Note keys, Oct - 1", acts: &[
        note(0, "note_0", "C", &[k(K::Z)]),
        note(1, "note_1", "C#", &[k(K::S)]),
        note(2, "note_2", "D", &[k(K::X)]),
        note(3, "note_3", "D#", &[k(K::D)]),
        note(4, "note_4", "E", &[k(K::C)]),
        note(5, "note_5", "F", &[k(K::V)]),
        note(6, "note_6", "F#", &[k(K::G)]),
        note(7, "note_7", "G", &[k(K::B)]),
        note(8, "note_8", "G#", &[k(K::H)]),
        note(9, "note_9", "A", &[k(K::N)]),
        note(10, "note_10", "A#", &[k(K::J)]),
        note(11, "note_11", "B", &[k(K::M)]),
    ] },
    Section { title: "Note keys, Oct", acts: &[
        note(12, "note_12", "C", &[k(K::Q), place(K::Comma)]),
        note(13, "note_13", "C#", &[k(K::Num2), k(K::L)]),
        note(14, "note_14", "D", &[k(K::W), place(K::Period)]),
        note(15, "note_15", "D#", &[k(K::Num3), place(K::Semicolon)]),
        note(16, "note_16", "E", &[k(K::E), place(K::Slash)]),
        note(17, "note_17", "F", &[k(K::R)]),
        note(18, "note_18", "F#", &[k(K::Num5)]),
        note(19, "note_19", "G", &[k(K::T)]),
        note(20, "note_20", "G#", &[k(K::Num6)]),
        note(21, "note_21", "A", &[k(K::Y)]),
        note(22, "note_22", "A#", &[k(K::Num7)]),
        note(23, "note_23", "B", &[k(K::U)]),
    ] },
    Section { title: "Note keys, Oct + 1", acts: &[
        note(24, "note_24", "C", &[k(K::I)]),
        note(25, "note_25", "C#", &[k(K::Num9)]),
        note(26, "note_26", "D", &[k(K::O)]),
        note(27, "note_27", "D#", &[k(K::Num0)]),
        note(28, "note_28", "E", &[k(K::P)]),
    ] },
];

pub fn acts() -> impl Iterator<Item = &'static Act> {
    SECTIONS.iter().flat_map(|s| s.acts.iter())
}

pub fn act(t: T) -> Option<&'static Act> {
    acts().find(|a| a.t == t)
}

pub fn by_name(name: &str) -> Option<&'static Act> {
    acts().find(|a| a.name == name)
}

fn section_of(t: T) -> &'static str {
    SECTIONS.iter().find(|s| s.acts.iter().any(|a| a.t == t)).map_or("", |s| s.title)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The action as a message names it: its label, and the heading it stands under on the Input tab.
pub fn named(t: T) -> String {
    format!("{} ({})", capital(act(t).map_or("", |a| a.label)), section_of(t))
}

fn overlap(a: T, b: T) -> bool {
    act(a).zip(act(b)).is_some_and(|(a, b)| a.at & b.at != 0)
}

/// Every action's keys as they stand: the defaults, with the composer's changes over them.
static MAP: LazyLock<Mutex<Vec<(T, Chord)>>> = LazyLock::new(|| Mutex::new(defaults()));

/// Where a mouse gesture is made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Clip,
    Timeline,
}

/// A mouse gesture a modifier key makes something else of: a row of the Input tab's Mouse section.
/// `slots` are what decides it -- the press, the click or the drag, and on what -- and two of a view's
/// gestures given the same keys clash where they share one: one of them could never happen. A click
/// and a drag on the same thing do not clash, a press with either does.
pub struct Gesture {
    /// keys.txt's name for it, which never changes
    pub name: &'static str,
    pub label: &'static str,
    pub view: View,
    slots: &'static [&'static str],
    pub ships: Mods,
}

pub const GESTURES: &[Gesture] = &[
    Gesture { name: "clip_copy", label: "copy the notes or commands dragged", view: View::Clip, slots: &["drag item"], ships: Mods::ALT },
    Gesture { name: "clip_gate", label: "a gate off on a step, or off again", view: View::Clip, slots: &["click grid"], ships: Mods::CTRL },
    Gesture { name: "clip_gate_on", label: "a gate on on a step, or off again", view: View::Clip, slots: &["click grid"], ships: Mods::CTRL_SHIFT },
    Gesture { name: "clip_pick", label: "add to the selection or take out, or band more", view: View::Clip,
              slots: &["click item", "drag item", "drag grid"], ships: Mods::SHIFT },
    Gesture { name: "clip_scribble", label: "a note on every step a double-click drags over", view: View::Clip, slots: &["double grid"], ships: Mods::SHIFT },
    Gesture { name: "clip_free", label: "a bend point dragged between semitones", view: View::Clip, slots: &["drag point"], ships: Mods::SHIFT },
    Gesture { name: "tl_link", label: "a linked copy of the clips dragged", view: View::Timeline, slots: &["drag clip"], ships: Mods::ALT },
    Gesture { name: "tl_copy", label: "a copy of the clips dragged", view: View::Timeline, slots: &["drag clip"], ships: Mods::ALT_SHIFT },
    Gesture { name: "tl_split", label: "split a clip where it is pressed", view: View::Timeline,
              slots: &["press clip", "click clip", "drag clip"], ships: Mods::CTRL },
    Gesture { name: "tl_pick", label: "add clips to the selection or take out, or band more", view: View::Timeline,
              slots: &["click clip", "drag clip", "drag rows"], ships: Mods::SHIFT },
    Gesture { name: "tl_zoom", label: "zoom to the span dragged on the ruler", view: View::Timeline, slots: &["drag ruler"], ships: Mods::CTRL },
    Gesture { name: "tl_range", label: "the record range, pressed or dragged on the ruler", view: View::Timeline,
              slots: &["press ruler", "drag ruler"], ships: Mods::SHIFT },
    Gesture { name: "tl_arm", label: "arm a voice for recording, its header clicked", view: View::Timeline, slots: &["click header"], ships: Mods::SHIFT },
];

/// Each gesture's keys as they stand, in `GESTURES`' order.
static MOUSE: LazyLock<Mutex<Vec<Mods>>> = LazyLock::new(|| Mutex::new(mouse_ships()));

fn mouse_ships() -> Vec<Mods> {
    GESTURES.iter().map(|g| g.ships).collect()
}

fn mouse_of(name: &str) -> Mods {
    let k = GESTURES.iter().position(|g| g.name == name).unwrap_or(0);
    MOUSE.lock().unwrap().get(k).copied().unwrap_or(GESTURES[k].ships)
}

/// The piano roll's gestures as they stand.
pub fn roll_mods() -> egui_daw::RollMods {
    egui_daw::RollMods { copy: mouse_of("clip_copy"), gate: mouse_of("clip_gate"), gate_on: mouse_of("clip_gate_on"), pick: mouse_of("clip_pick"),
                         scribble: mouse_of("clip_scribble"), free: mouse_of("clip_free") }
}

/// The timeline's gestures as they stand.
pub fn lane_mods() -> egui_daw::LaneMods {
    egui_daw::LaneMods { link: mouse_of("tl_link"), copy: mouse_of("tl_copy"), split: mouse_of("tl_split"), pick: mouse_of("tl_pick"),
                         zoom: mouse_of("tl_zoom"), range: mouse_of("tl_range") }
}

/// The keys a click on a voice's header arms it with.
pub fn arm_mods() -> Mods {
    mouse_of("tl_arm")
}

/// The gestures of `keys` whose keys are another's of the same view, in a place both are decided:
/// for each, the first it clashes with.
pub fn mouse_clashes(keys: &[Mods]) -> Vec<Option<usize>> {
    (0..GESTURES.len()).map(|a| (0..GESTURES.len()).find(|&b| {
        let (ga, gb) = (&GESTURES[a], &GESTURES[b]);
        a != b && ga.view == gb.view && keys[a] == keys[b] && clash_slots(ga.slots, gb.slots)
    })).collect()
}

// Two sets of slots meet: the same one, or a press and a click or a drag on the same thing.
fn clash_slots(a: &[&'static str], b: &[&'static str]) -> bool {
    let split = |s: &'static str| s.split_once(' ').unwrap_or(("", s));
    a.iter().any(|&x| b.iter().any(|&y| {
        let ((kx, ox), (ky, oy)) = (split(x), split(y));
        ox == oy && (kx == ky || kx == "press" || ky == "press")
    }))
}

// keys.txt's `mouse` lines: a gesture whose keys are not the ones it ships with.
fn mouse_text(keys: &[Mods]) -> String {
    GESTURES.iter().zip(keys).filter(|(g, m)| g.ships != **m).map(|(g, m)| format!("mouse {} {}\n", g.name, m.text())).collect()
}

// The gestures' keys keys.txt's text gives: as they ship, a line's over its gesture's.
fn parse_mouse(text: &str) -> Vec<Mods> {
    let mut keys = mouse_ships();
    for l in text.lines().filter_map(|l| l.strip_prefix("mouse ")) {
        let mut f = l.split_whitespace();
        if let (Some(k), Some(m)) = (f.next().and_then(|n| GESTURES.iter().position(|g| g.name == n)), f.next().and_then(Mods::parse)) {
            keys[k] = m;
        }
    }
    keys
}

/// The note key sections switched off, a bit each by the octave they play from Oct: bit 0 the one
/// under it, 1 Oct's own, 2 the one above. Their keys then play nothing and enter no note; while a
/// section is on, any other action given one of its keys does not hear it.
static NOTES_OFF: AtomicU8 = AtomicU8::new(0);

// keys.txt's names for them, on its `notes_off` line
const NOTES_NAMES: [&str; 3] = ["oct-1", "oct", "oct+1"];

/// The switch a section of note keys stands under, 0-2, or None for any other section.
pub fn notes_row(s: &Section) -> Option<usize> {
    match s.acts.first()?.t {
        T::Note(n) => Some(n as usize / 12),
        _ => None,
    }
}

pub fn notes_on(row: usize) -> bool {
    NOTES_OFF.load(Relaxed) & 1 << row == 0
}

fn is_note(t: T) -> bool {
    matches!(t, T::Note(_))
}

// A note plays while its section is on, with the sections `off` switches off; every other action
// is not switched.
fn on_in(off: u8, t: T) -> bool {
    !matches!(t, T::Note(n) if off & 1 << (n / 12) != 0)
}

fn switched_on(t: T) -> bool {
    on_in(NOTES_OFF.load(Relaxed), t)
}

// Whether `t`'s key `c` sets it off: a note's while its section is on, another action's while no
// note switched on has the same key -- the note keys come first.
fn heard_in(map: &[(T, Chord)], off: u8, t: T, c: Chord) -> bool {
    if is_note(t) {
        return on_in(off, t);
    }
    !map.iter().any(|&(u, d)| d == c && is_note(u) && on_in(off, u))
}

/// `t`'s keys that set it off, as the note key sections stand (`heard_in`).
pub fn keys_heard(t: T) -> Vec<Chord> {
    let (map, off) = (MAP.lock().unwrap(), NOTES_OFF.load(Relaxed));
    map.iter().filter(|b| b.0 == t && heard_in(&map, off, t, b.1)).map(|b| b.1).collect()
}

fn is_heard(t: T, c: Chord) -> bool {
    heard_in(&MAP.lock().unwrap(), NOTES_OFF.load(Relaxed), t, c)
}

// The note a section switched on plays on `c`, which another action given it does not hear.
fn note_on_key(c: Chord) -> Option<T> {
    MAP.lock().unwrap().iter().find(|&&(u, d)| d == c && is_note(u) && switched_on(u)).map(|b| b.0)
}

pub fn defaults() -> Vec<(T, Chord)> {
    acts().flat_map(|a| a.keys.iter().map(move |&c| (a.t, c))).collect()
}

pub fn chords(t: T) -> Vec<Chord> {
    MAP.lock().unwrap().iter().filter(|b| b.0 == t).map(|b| b.1).collect()
}

/// The first of an action's keys as a menu or a hover says it ("Ctrl+Shift+Z"), or None with none.
pub fn text(t: T) -> Option<String> {
    keys_heard(t).first().copied()
        .or_else(|| SECTIONS.iter().flat_map(|s| s.acts).find_map(|a| match a.takes {
            Takes::Fixed(c) if a.t == t => Some(c),
            _ => None,
        }))
        .map(|c| c.text())
}

/// The same, or what says there is no key, for a sentence that names the key.
pub fn text_or_none(t: T) -> String {
    text(t).unwrap_or_else(|| "no key".to_owned())
}

/// The note key a key going down is, held alone: the key a note playing is bound to, which its
/// release finds again (`lets_go`).
pub fn note_key(key: K, physical: Option<K>) -> Option<Chord> {
    MAP.lock().unwrap().iter().find(|&&(t, c)| is_note(t) && c.mods & !PLACE == 0 && c.hits(key, physical) && switched_on(t)).map(|b| b.1)
}

/// The note that note key `c` plays (`note_key`): 0 is C an octave under Oct.
pub fn note_of(c: Chord) -> Option<u8> {
    MAP.lock().unwrap().iter().find_map(|&(t, d)| match t {
        T::Note(n) if d == c && switched_on(t) => Some(n),
        _ => None,
    })
}

/// Whether a key is any note's key, whatever is held: a key let go ends its note however it was
/// held, and its section switched off as it was held.
pub fn is_note_key(key: K, physical: Option<K>) -> bool {
    MAP.lock().unwrap().iter().any(|&(t, c)| is_note(t) && c.hits(key, physical))
}

/// Whether a key let go is note key `c`, however it is held now.
pub fn lets_go(c: Chord, key: K, physical: Option<K>) -> bool {
    c.hits(key, physical)
}

pub fn mods_of(m: egui::Modifiers) -> u8 {
    mods_on(m, MAC)
}

// egui's `ctrl` is a Mac's Control key, and elsewhere the same key as its `command`.
fn mods_on(m: egui::Modifiers, mac: bool) -> u8 {
    (m.command as u8) * CTRL | (m.shift as u8) * SHIFT | (m.alt as u8) * ALT | ((mac && m.ctrl) as u8) * CONTROL
}

/// Modifier keys as the surface names them: a Mac's by its menus' signs, run together.
pub fn mods_text(m: Mods) -> String {
    if MAC {
        mod_caps((m.ctrl as u8) * CTRL | (m.shift as u8) * SHIFT | (m.alt as u8) * ALT, true).concat()
    } else {
        m.text()
    }
}

// The modifiers in `mods` as caps, in the order the system's menus put them: on a Mac Control,
// Option, Shift and Command, by their signs. Elsewhere only a keys.txt made on a Mac holds Control.
fn mod_caps(mods: u8, mac: bool) -> Vec<&'static str> {
    let names: [(u8, &str); 4] = if mac {
        [(CONTROL, "\u{2303}"), (ALT, "\u{2325}"), (SHIFT, "\u{21e7}"), (CTRL, "\u{2318}")]
    } else {
        [(CTRL, "Ctrl"), (SHIFT, "Shift"), (ALT, "Alt"), (CONTROL, "Control")]
    };
    names.into_iter().filter(|m| mods & m.0 != 0).map(|m| m.1).collect()
}

fn is_digit(k: K) -> bool {
    matches!(k, K::Num0 | K::Num1 | K::Num2 | K::Num3 | K::Num4 | K::Num5 | K::Num6 | K::Num7 | K::Num8 | K::Num9)
}

fn is_letter(k: K) -> bool {
    matches!(k, K::A | K::B | K::C | K::D | K::E | K::F | K::G | K::H | K::I | K::J | K::K | K::L | K::M | K::N | K::O | K::P
        | K::Q | K::R | K::S | K::T | K::U | K::V | K::W | K::X | K::Y | K::Z)
}

// The keys a US keyboard prints a sign on, which egui names its physical keys by.
fn is_sign(k: K) -> bool {
    matches!(k, K::Backtick | K::Minus | K::Equals | K::OpenBracket | K::CloseBracket | K::Backslash | K::Semicolon | K::Quote
        | K::Comma | K::Period | K::Slash)
}

// The signs egui names only by what a key types, which one layout types with Shift and another
// without: "+" is Shift+= on a US keyboard and a key of its own on a Swedish one.
fn is_typed(k: K) -> bool {
    matches!(k, K::Plus | K::Colon | K::Questionmark | K::Exclamationmark | K::Pipe | K::OpenCurlyBracket | K::CloseCurlyBracket)
}

// the numpad's digits, as the vendored egui-winit reports them: digit n is F25 + n
fn is_numpad(k: K) -> bool {
    matches!(k, K::F25 | K::F26 | K::F27 | K::F28 | K::F29 | K::F30 | K::F31 | K::F32 | K::F33 | K::F34)
}

/// egui names some keys held alone; a Listen waits for the key they are held with.
fn is_modifier(k: K) -> bool {
    matches!(k, K::ShiftLeft | K::ShiftRight | K::ControlLeft | K::ControlRight | K::AltLeft | K::AltRight | K::SuperLeft | K::SuperRight)
}

impl Chord {
    /// Whether a key event is this chord: its modifiers exactly, and its key. A numpad digit is the
    /// same with Ctrl held or not, as Blender's views are, and a sign egui names only by what it types
    /// with Shift or not, which is the layout's to say (`is_typed`).
    fn is(self, key: K, physical: Option<K>, m: egui::Modifiers) -> bool {
        self.is_on(key, physical, m, MAC)
    }

    fn is_on(self, key: K, physical: Option<K>, m: egui::Modifiers, mac: bool) -> bool {
        let (mods, own) = (mods_on(m, mac), self.mods & !PLACE);
        let numpad = is_numpad(self.key) && own & CTRL == 0 && mods & !CTRL == own;
        let typed = is_typed(self.key) && own & SHIFT == 0 && mods & !SHIFT == own;
        (mods == own || numpad || typed) && self.hits(key, physical)
    }

    // Whether a key event is this chord's key, whatever is held. egui names an event's key by what it
    // types where egui has a name for that and by its place where not, so a key read by its place is
    // the event's physical key. A digit is read by its place too, as the page keys and Shift+1/2/3
    // are, since egui names Shift+1 by the symbol it types.
    fn hits(self, key: K, physical: Option<K>) -> bool {
        if self.mods & PLACE != 0 {
            physical.unwrap_or(key) == self.key
        } else {
            key == self.key || (is_digit(self.key) && physical == Some(self.key))
        }
    }

    /// The chord a key event records, as `hits` reads it: by what it types, a digit by its place, or
    /// with `place` -- a note key's -- any key that types no letter by its place.
    fn of(key: K, physical: Option<K>, m: egui::Modifiers, place: bool) -> Chord {
        Chord::of_on(key, physical, m, place, MAC)
    }

    fn of_on(key: K, physical: Option<K>, m: egui::Modifiers, place: bool, mac: bool) -> Chord {
        let (key, flag) = match physical {
            Some(p) if place && !is_letter(key) && (is_letter(p) || is_sign(p)) => (p, PLACE),
            Some(p) if is_digit(p) && !is_digit(key) => (p, 0),
            _ => (key, 0),
        };
        // the Shift a sign may be typed with is no part of it (`is`)
        let mods = if is_typed(key) { mods_on(m, mac) & !SHIFT } else { mods_on(m, mac) };
        Chord { key, mods: mods | flag }
    }

    // As keys.txt names the modifiers, the same on every system, and a letter's place.
    fn mod_names(self) -> impl Iterator<Item = &'static str> {
        [(CTRL, "Ctrl"), (SHIFT, "Shift"), (ALT, "Alt"), (CONTROL, "Control"), (PLACE, "Place")].into_iter().filter(move |m| self.mods & m.0 != 0).map(|m| m.1)
    }

    /// The key as its cap reads: one read by its place as the keyboard in use prints it there, and a
    /// sign read by what it types as itself -- unless egui, having no name for what the key at that
    /// sign's place types, names that key by the place: then as printed there.
    fn cap(self) -> String {
        self.cap_by(super::keycaps::print)
    }

    fn cap_by(self, print: fn(K) -> Option<char>) -> String {
        let printed = print(self.key).filter(|&c| self.mods & PLACE != 0 || (is_sign(self.key) && K::from_name(&c.to_string()).is_none()));
        if let Some(c) = printed {
            return c.to_string();
        }
        match self.key {
            K::ArrowLeft => "Left",
            K::ArrowRight => "Right",
            K::ArrowUp => "Up",
            K::ArrowDown => "Down",
            K::Escape => "Esc",
            K::PageUp => "Page Up",
            K::PageDown => "Page Down",
            K::Minus => "-",
            K::Comma => ",",
            K::Period => ".",
            K::Semicolon => ";",
            K::Colon => ":",
            K::Slash => "/",
            K::Backslash => "\\",
            K::Plus => "+",
            K::Equals => "=",
            K::Quote => "'",
            K::Backtick => "`",
            K::OpenBracket => "[",
            K::CloseBracket => "]",
            K::Questionmark => "?",
            K::Exclamationmark => "!",
            K::Pipe => "|",
            K::OpenCurlyBracket => "{",
            K::CloseCurlyBracket => "}",
            key if is_numpad(key) => return format!("Num {}", key.name()[1..].parse::<u8>().map_or(0, |n| n - 25)),
            key => key.name(),
        }
        .to_owned()
    }

    /// The chord as a menu or a hover says it: "Ctrl+Shift+Z", and on a Mac its menus' signs run
    /// together with the key.
    pub fn text(self) -> String {
        self.text_on(MAC)
    }

    fn text_on(self, mac: bool) -> String {
        self.caps_on(mac).join(if mac { "" } else { "+" })
    }

    /// The caps the Input tab draws for it, the modifiers first.
    fn caps(self) -> Vec<String> {
        self.caps_on(MAC)
    }

    fn caps_on(self, mac: bool) -> Vec<String> {
        mod_caps(self.mods, mac).into_iter().map(str::to_owned).chain(std::iter::once(self.cap())).collect()
    }

    /// As keys.txt keeps it, in egui's own names, which it reads back: "Ctrl+Shift+Z", "Minus".
    fn file_text(self) -> String {
        self.mod_names().chain(std::iter::once(self.key.name())).collect::<Vec<_>>().join("+")
    }

    fn parse(s: &str) -> Option<Chord> {
        let mut parts: Vec<&str> = s.split('+').collect();
        let key = K::from_name(parts.pop()?)?;
        let mut mods = 0;
        for p in parts {
            mods |= match p {
                "Ctrl" => CTRL,
                "Shift" => SHIFT,
                "Alt" => ALT,
                "Control" => CONTROL,
                "Place" => PLACE,
                _ => return None,
            };
        }
        Some(Chord { key, mods })
    }
}

/// Whether a key pressed this pass sets off `t`, or a MIDI binding did (`fire`). Key repeats count,
/// as egui's `key_pressed` counts them.
pub fn hit(i: &egui::InputState, t: T) -> bool {
    fired(t) || pressed(i, t, true)
}

/// The same, without the repeats a held key sends.
pub fn hit_once(i: &egui::InputState, t: T) -> bool {
    fired(t) || pressed(i, t, false)
}

/// Whether a key pressed in a window of its own sets off `t`: its keys alone, since MIDI sets the
/// step off in the main window, where `hit` hears it.
pub fn hit_key(i: &egui::InputState, t: T) -> bool {
    pressed(i, t, true)
}

fn pressed(i: &egui::InputState, t: T, repeats: bool) -> bool {
    let cs = keys_heard(t);
    i.events.iter().any(|e| match e {
        egui::Event::Key { key, physical_key, pressed: true, repeat, modifiers } => {
            (repeats || !repeat) && cs.iter().any(|c| c.is(*key, *physical_key, *modifiers))
        }
        _ => false,
    })
}

/// Whether `t` is set off this pass, taking its keys off the input, their repeats too, so nothing
/// read after this hears them; with `repeats` false a repeat alone sets nothing off.
pub fn take(ctx: &egui::Context, t: T, repeats: bool) -> bool {
    let cs = keys_heard(t);
    let fired = take_fired(t);
    let hit = ctx.input_mut(|i| {
        let mut hit = false;
        i.events.retain(|e| match e {
            egui::Event::Key { key, physical_key, pressed: true, repeat, modifiers } if cs.iter().any(|c| c.is(*key, *physical_key, *modifiers)) => {
                hit |= repeats || !repeat;
                false
            }
            _ => true,
        });
        hit
    });
    hit || fired
}

/// The first of `among` a key event sets off, for a view that reads its keys one event at a time.
pub fn action_of(key: K, physical: Option<K>, m: egui::Modifiers, among: &[T]) -> Option<T> {
    let map = MAP.lock().unwrap();
    let off = NOTES_OFF.load(Relaxed);
    among.iter().copied().find(|&t| map.iter().any(|b| b.0 == t && b.1.is(key, physical, m) && heard_in(&map, off, t, b.1)))
}

/// Those of `among` MIDI set off this pass, taken, for the same view.
pub fn take_fired_of(among: &[T]) -> Vec<T> {
    let mut f = FIRED.lock().unwrap();
    let got: Vec<T> = f.iter().copied().filter(|t| among.contains(t)).collect();
    f.retain(|t| !among.contains(t));
    got
}

/// The steps MIDI set off this pass, for the reads of their keys to hear: a MIDI binding acts where
/// its keys would. Cleared as each pass begins (`new_pass`), after every read of the pass before.
static FIRED: Mutex<Vec<T>> = Mutex::new(Vec::new());

pub fn fire(t: T) {
    FIRED.lock().unwrap().push(t);
}

pub fn new_pass() {
    FIRED.lock().unwrap().clear();
}

fn fired(t: T) -> bool {
    FIRED.lock().unwrap().contains(&t)
}

fn take_fired(t: T) -> bool {
    let mut f = FIRED.lock().unwrap();
    let had = f.contains(&t);
    f.retain(|&x| x != t);
    had
}

/// Adds `c` to `t`'s keys -- an action may have several -- and takes it off every other action
/// read where `t` is, which would hear it too: returns those. A note and another action keep a key
/// they share, the note's section switched on or off saying which of them hears it.
pub fn assign(t: T, c: Chord) -> Vec<T> {
    assign_in(&mut MAP.lock().unwrap(), t, c)
}

fn assign_in(map: &mut Vec<(T, Chord)>, t: T, c: Chord) -> Vec<T> {
    if map.contains(&(t, c)) {
        return Vec::new();
    }
    let lost: Vec<T> = map.iter().filter(|b| b.0 != t && b.1 == c && overlap(t, b.0) && is_note(t) == is_note(b.0)).map(|b| b.0).collect();
    map.retain(|b| !(b.1 == c && lost.contains(&b.0)));
    map.push((t, c));
    sort(map);
    lost
}

pub fn remove(t: T, c: Chord) {
    MAP.lock().unwrap().retain(|&b| b != (t, c));
}

/// `t`'s own keys back, each taken off whatever else holds it where `t` is read: returns those.
pub fn reset(t: T) -> Vec<T> {
    reset_in(&mut MAP.lock().unwrap(), t)
}

fn reset_in(map: &mut Vec<(T, Chord)>, t: T) -> Vec<T> {
    let Some(a) = act(t) else { return Vec::new() };
    let lost: Vec<T> = map.iter().filter(|b| b.0 != t && a.keys.contains(&b.1) && overlap(t, b.0) && is_note(t) == is_note(b.0)).map(|b| b.0).collect();
    map.retain(|b| b.0 != t && !(a.keys.contains(&b.1) && lost.contains(&b.0)));
    map.extend(a.keys.iter().map(|&c| (t, c)));
    sort(map);
    lost
}

pub fn reset_all() {
    *MAP.lock().unwrap() = defaults();
    NOTES_OFF.store(0, Relaxed);
}

pub fn is_default(t: T) -> bool {
    is_default_in(&MAP.lock().unwrap(), t)
}

fn is_default_in(map: &[(T, Chord)], t: T) -> bool {
    act(t).is_some_and(|a| map.iter().filter(|b| b.0 == t).map(|b| b.1).eq(a.keys.iter().copied()))
}

pub fn all_default() -> bool {
    *MAP.lock().unwrap() == defaults() && NOTES_OFF.load(Relaxed) == 0
}

// In the table's order, each action's keys in the order they were put on it, so a file and a
// drawing read the same whichever order the changes came in.
fn sort(map: &mut [(T, Chord)]) {
    let place = |t: T| acts().position(|a| a.t == t).unwrap_or(usize::MAX);
    map.sort_by_key(|b| place(b.0));
}

/// keys.txt: a line for each action whose keys are not its defaults -- its name, then its keys, or
/// "none" -- so a default changed by a later version still reaches every action left alone; and
/// the note key sections switched off.
pub fn file_text() -> String {
    file_text_of(&MAP.lock().unwrap()) + &notes_text(NOTES_OFF.load(Relaxed)) + &mouse_text(&MOUSE.lock().unwrap())
}

// The `notes_off` line, naming the sections `off` switches off: none while every one is on.
fn notes_text(off: u8) -> String {
    let names: Vec<&str> = (0..3).filter(|r| off & 1 << r != 0).map(|r| NOTES_NAMES[r]).collect();
    if names.is_empty() { String::new() } else { format!("notes_off {}\n", names.join(" ")) }
}

// The note key sections keys.txt's text switches off, as `NOTES_OFF` keeps them.
fn parse_notes(text: &str) -> u8 {
    text.lines().filter_map(|l| l.strip_prefix("notes_off ")).flat_map(str::split_whitespace)
        .filter_map(|w| NOTES_NAMES.iter().position(|&n| n == w)).fold(0, |off, r| off | 1 << r)
}

fn file_text_of(map: &[(T, Chord)]) -> String {
    let mut s = String::new();
    for a in acts().filter(|a| matches!(a.takes, Takes::Both | Takes::Keys) && !is_default_in(map, a.t)) {
        let cs: Vec<String> = map.iter().filter(|b| b.0 == a.t).map(|b| b.1.file_text()).collect();
        let keys = if cs.is_empty() { "none".to_owned() } else { cs.join(" ") };
        s += &format!("{} {keys}\n", a.name);
    }
    s
}

/// The bindings keys.txt's text gives: the defaults, and each line's keys over its action's. A line
/// naming no action that takes keys, and a key egui has no name for, are left out.
pub fn parse_file(text: &str) -> Vec<(T, Chord)> {
    let mut map = defaults();
    for l in text.lines() {
        let mut f = l.split_whitespace();
        let Some(a) = f.next().and_then(by_name).filter(|a| matches!(a.takes, Takes::Both | Takes::Keys)) else { continue };
        let cs: Vec<Chord> = f.filter(|w| *w != "none").filter_map(Chord::parse).collect();
        map.retain(|b| b.0 != a.t);
        map.extend(cs.into_iter().map(|c| (a.t, c)));
    }
    sort(&mut map);
    map
}

// A keys file's first line, what Load keys... looks for: a file without it would load as the keys
// as they ship, since a line naming nothing is left out.
const KEYS_FILE_HEAD: &str = "SIDbase keys";

/// What Save keys... writes: the head, then the keys as keys.txt keeps them -- each action whose keys
/// differ from what it ships with, so a default changed by a later version reaches every action the
/// file leaves alone, the note key sections switched off and the mouse gestures' keys. MIDI stays
/// out: it is the controller's.
pub fn keys_file_text() -> String {
    format!("{KEYS_FILE_HEAD}\n{}", file_text())
}

/// Load keys...: the keys a keys file gives in place of these, the defaults with its lines over them,
/// as one undo step. Refused where the text is not a keys file; false, and no step, where the keys
/// are already as it has them.
pub fn load_keys_file(text: &str, desc: String) -> Result<bool, String> {
    if text.lines().map(str::trim).find(|l| !l.is_empty()) != Some(KEYS_FILE_HEAD) {
        return Err(format!("it is not a SIDbase keys file: its first line is not \"{KEYS_FILE_HEAD}\""));
    }
    let (map, off, mouse) = (parse_file(text), parse_notes(text), parse_mouse(text));
    if *MAP.lock().unwrap() == map && NOTES_OFF.load(Relaxed) == off && *MOUSE.lock().unwrap() == mouse {
        return Ok(false);
    }
    let before = file_text();
    *MAP.lock().unwrap() = map;
    NOTES_OFF.store(off, Relaxed);
    *MOUSE.lock().unwrap() = mouse;
    record(desc, before);
    Ok(true)
}

fn path() -> Option<std::path::PathBuf> {
    super::midi_map_path().map(|p| p.with_file_name("keys.txt"))
}

/// keys.txt, read as the editor starts.
pub fn load_file() {
    if let Some(t) = path().and_then(|p| std::fs::read_to_string(p).ok()) {
        *MAP.lock().unwrap() = parse_file(&t);
        NOTES_OFF.store(parse_notes(&t), Relaxed);
        *MOUSE.lock().unwrap() = parse_mouse(&t);
    }
}

fn save() {
    let Some(p) = path() else { return };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, file_text());
}

// A key changed is an undo step, in the song's history though it changes no song
// (`sidcore::commit_extra`, which leaves the song as saved as it was): the step carries keys.txt's
// text before the change and after it, which `follow_history` puts back as the history's cursor moves.
// The keys are the editor's all the same: kept in keys.txt, not in the song.
const SEP: char = '\u{1f}';

fn record(desc: String, before: String) {
    sidcore::commit_extra(desc, format!("{before}{SEP}{}", file_text()));
    save();
}

/// The keys where the undo history stands: as the last key step at or before its cursor left them,
/// or as the first one after it found them; with no key step in the history, as they are.
pub fn follow_history() {
    let (extras, at) = sidcore::history_extras();
    let half = |e: &str, k: usize| e.split(SEP).nth(k).unwrap_or("").to_owned();
    let text = extras.iter().take(at + 1).rev().find_map(|e| e.as_deref()).map(|e| half(e, 1))
        .or_else(|| extras.iter().skip(at + 1).find_map(|e| e.as_deref()).map(|e| half(e, 0)));
    let Some(text) = text else { return };
    let (map, off, mouse) = (parse_file(&text), parse_notes(&text), parse_mouse(&text));
    let mut now = MAP.lock().unwrap();
    if *now != map || NOTES_OFF.load(Relaxed) != off || *MOUSE.lock().unwrap() != mouse {
        *now = map;
        NOTES_OFF.store(off, Relaxed);
        *MOUSE.lock().unwrap() = mouse;
        drop(now);
        save();
    }
}

/// Give gesture `k` the keys `m`: an undo step, as a key put on an action is.
pub fn set_mouse(k: usize, m: Mods) {
    let Some(g) = GESTURES.get(k) else { return };
    let before = file_text();
    MOUSE.lock().unwrap()[k] = m;
    record(format!("{} on {}", capital(g.label), mods_text(m)), before);
}

/// Each gesture's keys as they stand, in `GESTURES`' order.
pub fn mouse_now() -> Vec<Mods> {
    MOUSE.lock().unwrap().clone()
}

/// What a Listen heard in a pass, from `listen_keys`.
pub enum Heard {
    Nothing,
    /// Esc, which stops a Listen
    Stop,
    Key(Chord),
}

/// A Listen's key: the first key pressed this pass, taken off the input with every other key and the
/// text and clipboard events they make, so nothing else in the pass acts on it; by its place for a
/// note (`Chord::of`).
pub fn listen_keys(ctx: &egui::Context, place: bool) -> Heard {
    ctx.input_mut(|i| {
        let heard = i.events.iter().find_map(|e| match e {
            egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } if !is_modifier(*key) => {
                Some(if *key == K::Escape && mods_of(*modifiers) == 0 { Heard::Stop } else { Heard::Key(Chord::of(*key, *physical_key, *modifiers, place)) })
            }
            _ => None,
        });
        i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_)));
        heard.unwrap_or(Heard::Nothing)
    })
}

// ---------------------------------------------------------------------------------------------
// The tab.

/// The Input tab as drawn: each row's action, its rect, its Listen's, each key's caps, its x and
/// whether it is dimmed, and the MIDI cell. Kept in every build: it is a few hundred rects a pass.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct InputView {
    pub rows: Vec<(T, Rect, Rect, Vec<(Chord, Rect, Rect, bool)>, Rect)>,
    pub listening: Option<T>,
    pub columns: usize,
    /// Restore default keys
    pub defaults: Option<Rect>,
    /// Load keys... and Save keys...
    pub load: Option<Rect>,
    pub save: Option<Rect>,
    /// each note key section's switch, by its row (`notes_row`)
    pub switches: Vec<(usize, Rect)>,
    /// the Mouse section's rows: each gesture's row, its list of keys, and whether it stands red
    pub mouse: Vec<(usize, Rect, Rect, bool)>,
    /// the part under the band that scrolls
    pub body: Option<Rect>,
}

// The Mouse section, under the keys: each gesture a modifier key makes something else of, its keys
// in a list at the row's end, under the view it is made in -- side by side where the page is wide
// enough. A row whose keys another of its view takes, where both are decided, stands red, and so
// does that one.
fn mouse_section(ui: &mut egui::Ui, w: f32, view: &mut InputView) {
    let pal = pal();
    let keys = mouse_now();
    let clashes = mouse_clashes(&keys);
    let (rh, hh) = (egui_daw::ts(ROW_H), egui_daw::ts(HEAD_H));
    let views = [(View::Clip, "Mouse in the clip editor"), (View::Timeline, "Mouse on the timeline")];
    let two = w >= 2.0 * egui_daw::ts(COL_MIN) + COL_GAP;
    let cw = if two { (w - COL_GAP) / 2.0 } else { w };
    let block = |v: View| hh + GESTURES.iter().filter(|g| g.view == v).count() as f32 * rh + SECT_GAP;
    let total = if two { block(View::Clip).max(block(View::Timeline)) } else { block(View::Clip) + block(View::Timeline) };
    let (area, _) = ui.allocate_exact_size(egui::vec2(w + 24.0, total + 8.0), egui::Sense::hover());
    let p = ui.painter().clone();
    let head = egui_daw::text::bold(ui.ctx(), egui_daw::ts(12.5)).unwrap_or_else(|| egui_daw::prop(12.5));
    let lw = egui_daw::ts(118.0);
    for (n, (v, title)) in views.into_iter().enumerate() {
        let (x, mut y) = if two {
            (area.left() + 12.0 + n as f32 * (cw + COL_GAP), area.top())
        } else {
            (area.left() + 12.0, area.top() + if n == 0 { 0.0 } else { block(View::Clip) })
        };
        p.text(egui::pos2(x, y + hh - 7.0), egui::Align2::LEFT_BOTTOM, title.to_uppercase(), head.clone(), pal.accent_lit);
        p.hline(x..=x + cw, y + hh - 3.0, egui::Stroke::new(1.0, pal.accent.gamma_multiply(0.6)));
        y += hh;
        for (k, g) in GESTURES.iter().enumerate().filter(|(_, g)| g.view == v) {
            let row = Rect::from_min_size(egui::pos2(x - 4.0, y), egui::vec2(cw + 8.0, rh));
            let red = clashes[k].is_some();
            if red {
                p.rect_filled(row, egui::CornerRadius::same(3), pal.warn.gamma_multiply(0.18));
                p.rect_stroke(row, egui::CornerRadius::same(3), egui::Stroke::new(1.0, pal.warn), egui::StrokeKind::Inside);
            }
            let lr = Rect::from_min_max(egui::pos2(x + cw - lw, row.top() + 1.0), egui::pos2(x + cw, row.bottom() - 1.0));
            let mut job = egui::text::LayoutJob::simple_singleline(capital(g.label), egui_daw::prop(12.0), pal.text);
            job.wrap = egui::text::TextWrapping { max_width: (lr.left() - 10.0 - x).max(40.0), max_rows: 1, break_anywhere: false, overflow_character: Some('.') };
            let gl = p.layout_job(job);
            p.galley(egui::pos2(x + 2.0, row.center().y - gl.size().y * 0.5), gl, pal.text);
            let why = match clashes[k] {
                Some(o) => format!("Its keys, {}, are also those of \"{}\" here, where both are decided, so one of the two can \
                                    never happen. Give one of them other keys.", mods_text(keys[k]), GESTURES[o].label),
                None => format!("The keys held for it: {} as SIDbase ships.", mods_text(g.ships)),
            };
            let mut m = keys[k];
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(lr));
            egui::ComboBox::from_id_salt(("mouse_keys", g.name)).width(lr.width()).selected_text(mods_text(m))
                .show_ui(&mut child, |ui| {
                    for c in Mods::CHOICES {
                        let t = if c == g.ships { format!("{} (as it ships)", mods_text(c)) } else { mods_text(c) };
                        ui.selectable_value(&mut m, c, t);
                    }
                })
                .response
                .on_hover_text(&why);
            ui.interact(row, egui::Id::unique(("mouse_row", g.name)), egui::Sense::hover()).on_hover_text(why);
            if m != keys[k] {
                set_mouse(k, m);
            }
            view.mouse.push((k, row, lr, red));
            y += rh;
        }
    }
}

const ROW_H: f32 = 21.0;
const HEAD_H: f32 = 26.0;
const SECT_GAP: f32 = 12.0;
// a column narrower than this leaves a label and its keys too little room to read
const COL_MIN: f32 = 400.0;
const COL_GAP: f32 = 28.0;

fn section_h(s: &Section) -> f32 {
    egui_daw::ts(HEAD_H) + s.acts.len() as f32 * egui_daw::ts(ROW_H) + SECT_GAP
}

// The sections in as many columns as `w` holds, in their order down each column and across: a column
// ends where the next section's middle would stand past an even share of the whole height.
fn columns(w: f32) -> Vec<std::ops::Range<usize>> {
    let n = (((w + COL_GAP) / (egui_daw::ts(COL_MIN) + COL_GAP)).floor() as usize).clamp(1, SECTIONS.len());
    let share = SECTIONS.iter().map(section_h).sum::<f32>() / n as f32;
    let mut cols = Vec::new();
    let (mut start, mut acc) = (0, 0.0);
    for (i, s) in SECTIONS.iter().enumerate() {
        if i > start && cols.len() + 1 < n && acc + section_h(s) * 0.5 > share {
            cols.push(start..i);
            start = i;
            acc = 0.0;
        }
        acc += section_h(s);
    }
    cols.push(start..SECTIONS.len());
    cols
}

// A chord's caps, the last flush with `right`, on the row's middle `y`: returns the rect they take.
fn paint_caps(p: &egui::Painter, c: Chord, right: f32, y: f32, ink: Color32, dim: bool) -> Rect {
    let pal = pal();
    let h = egui_daw::ts(16.0);
    let mut x = right;
    let mut r = Rect::NOTHING;
    for cap in c.caps().iter().rev() {
        let g = p.layout_no_wrap(cap.clone(), egui_daw::prop(10.5), ink);
        let w = (g.size().x + 8.0).max(h);
        let cr = Rect::from_min_size(egui::pos2(x - w, y - h * 0.5), egui::vec2(w, h));
        p.rect_filled(cr, egui::CornerRadius::same(3), if dim { pal.panel } else { pal.control });
        p.rect_stroke(cr, egui::CornerRadius::same(3), egui::Stroke::new(1.0, pal.grid), egui::StrokeKind::Inside);
        p.galley(egui::pos2(cr.center().x - g.size().x * 0.5, cr.center().y - g.size().y * 0.5), g, ink);
        r = r.union(cr);
        x -= w + 3.0;
    }
    r
}

// A chord's width as `paint_caps` lays it out.
fn caps_w(p: &egui::Painter, c: Chord) -> f32 {
    let h = egui_daw::ts(16.0);
    c.caps().iter().map(|cap| (p.layout_no_wrap(cap.clone(), egui_daw::prop(10.5), Color32::WHITE).size().x + 8.0).max(h) + 3.0).sum::<f32>() - 3.0
}

// A MIDI source as the cell says it, short: the controller and the channel are on its hover.
fn short_src(s: MidiSrc) -> String {
    match s {
        MidiSrc::Cc(_, c) => format!("CC {c}"),
        MidiSrc::Note(_, n) => format!("Key {n}"),
    }
}

impl super::Editor {
    // Preferences' Keys, in `rect`: a band saying what a row's dot listens for, or how the rows are
    // worked, with Restore default keys at its end, over the sections of actions in columns as wide
    // as the room allows.
    pub(super) fn keys_section(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let pal = pal();
        let mut view = InputView { listening: self.listen.map(|l| l.0), ..Default::default() };
        {
            let line = match self.listen.map(|l| l.0) {
                Some(t) => format!("Listening for {}: {}. Esc stops.", capital(act(t).map_or("", |a| a.label)), match act(t).map(|a| a.takes) {
                    Some(Takes::Midi) => "move a knob, fader or wheel on a MIDI controller",
                    Some(Takes::Keys) => "press the key that is to play it",
                    Some(Takes::Fixed(_)) => "press a key or a button on a MIDI controller",
                    _ => "press a key, or a key, button or knob on a MIDI controller",
                }),
                None => "A row's dot listens: press a key to add it to the row's keys, or move a MIDI control. The x on \
                         a key removes it, and a right-click on a row has the rest.".to_owned(),
            };
            // short of Load keys..., Save keys... and Restore default keys, which stand at its right
            // end, on two or three lines where the band is narrow
            let (tx, dw, fw) = (rect.left() + 12.0, egui_daw::ts(130.0), egui_daw::ts(84.0));
            let room = rect.right() - 6.0 - dw - 2.0 * (fw + 6.0) - 10.0 - tx;
            let mut job = egui::text::LayoutJob::simple_singleline(line, egui_daw::prop(11.0),
                                                                     if self.listen.is_some() { MIDI_LEARN_COL } else { pal.text_dim });
            job.wrap = egui::text::TextWrapping { max_width: room.max(0.0), max_rows: 3, break_anywhere: false, overflow_character: Some('.') };
            let g = ui.painter().layout_job(job);
            let hdr = Rect::from_min_size(rect.min, egui::vec2(rect.width(), egui_daw::ts(24.0).max(g.size().y + 8.0)));
            ui.painter().rect_filled(hdr, egui::CornerRadius::ZERO, pal.header);
            ui.painter().galley(egui::pos2(tx, hdr.center().y - g.size().y * 0.5), g, pal.text_dim);
            let body = Rect::from_min_max(egui::pos2(rect.left(), hdr.bottom()), rect.max);
            view.body = Some(body);
            let mut col = ui.new_child(egui::UiBuilder::new().max_rect(body));
            egui::ScrollArea::vertical().id_salt("input_page").auto_shrink([false, false]).show(&mut col, |ui| {
                let w = ui.available_width() - 24.0;
                let cols = columns(w);
                let n = cols.len();
                let cw = (w - COL_GAP * (n as f32 - 1.0)) / n as f32;
                let tall = cols.iter().map(|r| SECTIONS[r.clone()].iter().map(section_h).sum::<f32>()).fold(0.0, f32::max);
                let (area, _) = ui.allocate_exact_size(egui::vec2(w + 24.0, tall + 16.0), egui::Sense::hover());
                view.columns = n;
                for (ci, r) in cols.iter().enumerate() {
                    let x0 = area.left() + 12.0 + ci as f32 * (cw + COL_GAP);
                    let mut y = area.top() + 8.0;
                    for s in &SECTIONS[r.clone()] {
                        y = self.input_section(ui, s, x0, cw, y, &mut view);
                    }
                }
                mouse_section(ui, w, &mut view);
            });
            // Every key as it ships, in the band -- put() after the body, as the pages do: the band
            // is painted before the content is laid out.
            let cy = hdr.center().y;
            let dr = Rect::from_min_size(egui::pos2(hdr.right() - 6.0 - dw, cy - egui_daw::ts(10.0)), egui::vec2(dw, egui_daw::ts(20.0)));
            let all = all_default();
            let d = ui.add_enabled_ui(!all, |ui| ui.put(dr, egui::Button::new(egui::RichText::new("Restore default keys").size(egui_daw::ts(11.0)))))
                .inner
                .on_hover_text("Every action's keys back to the ones it ships with, every section of note keys switched on. MIDI stays as it is.")
                .on_disabled_hover_text("Every key is the one it ships with");
            if d.clicked() {
                let before = file_text();
                reset_all();
                record("Every key as it ships".to_owned(), before);
            }
            view.defaults = Some(dr);
            let file = |k: f32| Rect::from_min_size(egui::pos2(dr.left() - k * (fw + 6.0), dr.top()), egui::vec2(fw, dr.height()));
            let (lr, sr) = (file(2.0), file(1.0));
            if ui.put(lr, egui::Button::new(egui::RichText::new("Load keys...").size(egui_daw::ts(11.0))))
                .on_hover_text("The keys of a .sidkeys file in place of these, as one undo step. MIDI stays as it is.")
                .clicked()
            {
                self.dialog = Some(super::PendingDialog::LoadKeys);
            }
            if ui.put(sr, egui::Button::new(egui::RichText::new("Save keys...").size(egui_daw::ts(11.0))))
                .on_hover_text("These keys to a .sidkeys file, to load here again, on another computer, or somebody else's.")
                .clicked()
            {
                self.dialog = Some(super::PendingDialog::SaveKeys);
            }
            (view.load, view.save) = (Some(lr), Some(sr));
        }
        let _ = view;
    }

    // One section at `y`, its heading and its rows, in a column `w` wide at `x`: returns where the
    // next section starts.
    fn input_section(&mut self, ui: &mut egui::Ui, s: &'static Section, x: f32, w: f32, mut y: f32, view: &mut InputView) -> f32 {
        let pal = pal();
        let p = ui.painter().clone();
        let head = egui_daw::text::bold(ui.ctx(), egui_daw::ts(12.5)).unwrap_or_else(|| egui_daw::prop(12.5));
        let hh = egui_daw::ts(HEAD_H);
        p.text(egui::pos2(x, y + hh - 7.0), egui::Align2::LEFT_BOTTOM, s.title.to_uppercase(), head, pal.accent_lit);
        p.hline(x..=x + w, y + hh - 3.0, egui::Stroke::new(1.0, pal.accent.gamma_multiply(0.6)));
        y += hh;
        let rh = egui_daw::ts(ROW_H);
        // Listen before the label, as the transport's Record dot, in front of what the row does and an
        // icon for the room; then the keys, and the MIDI cell at the right end
        let bw = egui_daw::ts(18.0);
        let mw = egui_daw::ts(80.0);
        // the dot dimmed at rest, a column of them reading as one control rather than a hundred
        let dim = Palette { text: pal.text_dim, ..*pal };
        // a note key section's switch, on its heading over the keys
        if let Some(r) = notes_row(s) {
            let (sw, sh) = (egui_daw::ts(34.0), egui_daw::ts(18.0));
            let sr = Rect::from_min_size(egui::pos2(x + w - mw - 10.0 - sw, y - hh + (hh - 4.0 - sh) * 0.5), egui::vec2(sw, sh));
            let on = notes_on(r);
            if egui_daw::Switch::new().size(sw, sh).show(&mut ui.new_child(egui::UiBuilder::new().max_rect(sr)), pal, on)
                .on_hover_text("On: these keys play notes, and other actions on them do nothing. Off: those actions get them.")
                .clicked()
            {
                self.switch_notes(r, s.title);
            }
            view.switches.push((r, sr));
        }
        for a in s.acts {
            let row = Rect::from_min_size(egui::pos2(x - 4.0, y), egui::vec2(w + 8.0, rh));
            let cy = row.center().y;
            let resp = ui.interact(row, egui::Id::unique(("input_row", a.name)), egui::Sense::click());
            let listening = self.listen.is_some_and(|l| l.0 == a.t);
            if listening {
                p.rect_filled(row, egui::CornerRadius::same(3), MIDI_LEARN_COL.gamma_multiply(0.18));
                p.rect_stroke(row, egui::CornerRadius::same(3), egui::Stroke::new(1.0, MIDI_LEARN_COL), egui::StrokeKind::Inside);
            } else if resp.hovered() {
                p.rect_filled(row, egui::CornerRadius::same(3), pal.control.gamma_multiply(0.7));
            }
            let lr = Rect::from_min_size(egui::pos2(x - 2.0, cy - bw * 0.5), egui::vec2(bw, bw));
            let lx = lr.right() + 6.0;
            let mr = Rect::from_min_max(egui::pos2(x + w - mw, row.top()), egui::pos2(x + w, row.bottom()));
            let kx = mr.left() - 10.0;
            let fixed = matches!(a.takes, Takes::Fixed(_));
            let caps: Vec<Chord> = match a.takes {
                Takes::Fixed(c) => vec![c],
                Takes::Midi => Vec::new(),
                _ => chords(a.t),
            };
            let keys_w: f32 = caps.iter().map(|&c| caps_w(&p, c) + 8.0).sum();
            let off = !switched_on(a.t);
            let ink = if off { pal.text_dim } else { pal.text };
            let mut job = egui::text::LayoutJob::simple_singleline(capital(a.label), egui_daw::prop(12.0), ink);
            job.wrap = egui::text::TextWrapping { max_width: (kx - keys_w - 10.0 - lx).max(40.0), max_rows: 1, break_anywhere: false, overflow_character: Some('.') };
            let g = p.layout_job(job);
            p.galley(egui::pos2(lx, cy - g.size().y * 0.5), g, ink);
            // The keys, right to left from the MIDI cell. Each has an x on it while the row is under the
            // pointer, which takes that key off (the remove drawn on the thing it removes).
            let mut right = kx;
            let mut drawn = Vec::new();
            let mut gone = None;
            for &c in caps.iter().rev() {
                // a key no read hears: a note's while its section is off, another action's while a note has it
                let inert = !fixed && !is_heard(a.t, c);
                let cr = paint_caps(&p, c, right, cy, if fixed || inert { pal.text_dim } else { pal.text }, fixed || inert);
                let xr = Rect::from_center_size(cr.right_top() + egui::vec2(-1.0, 1.0), egui::vec2(egui_daw::ts(12.0), egui_daw::ts(12.0)));
                if let Some(n) = note_on_key(c).filter(|_| inert && !is_note(a.t)) {
                    ui.interact(cr, egui::Id::unique(("input_inert", a.name, c.key.name(), c.mods)), egui::Sense::hover())
                        .on_hover_text(format!("{} plays {} while that section is switched on, and does this only while it is off.", c.text(), named(n)));
                }
                if fixed {
                    ui.interact(cr, egui::Id::unique(("input_fixed", a.name)), egui::Sense::hover()).on_hover_text(if c.key == K::Escape {
                        "Esc backs out of everything, so it can't move. MIDI can take it too."
                    } else {
                        "Every text field uses it, so it can't move. MIDI can take it too."
                    });
                } else if !listening && (resp.hovered() || ui.rect_contains_pointer(xr)) {
                    let hot = ui.rect_contains_pointer(xr);
                    p.circle_filled(xr.center(), xr.width() * 0.5, if hot { pal.warn.gamma_multiply(1.35) } else { pal.warn });
                    let d = xr.width() * 0.2;
                    for s in [-1.0, 1.0] {
                        p.line_segment([xr.center() + egui::vec2(-d, -d * s), xr.center() + egui::vec2(d, d * s)], egui::Stroke::new(1.5, pal.on_accent));
                    }
                    if ui.interact(xr, egui::Id::unique(("input_x", a.name, c.key.name(), c.mods)), egui::Sense::click())
                        .on_hover_text(format!("Remove {} from {}", c.text(), capital(a.label)))
                        .clicked()
                    {
                        gone = Some(c);
                    }
                }
                drawn.push((c, cr, xr, fixed || inert));
                right = cr.left() - 8.0;
            }
            // in the keys' own order, as the row reads, where they were painted from the right
            drawn.reverse();
            if let Some(c) = gone {
                let before = file_text();
                remove(a.t, c);
                record(format!("Key {} off: {}", c.text(), capital(a.label)), before);
            }
            if caps.is_empty() {
                p.text(egui::pos2(kx, cy), egui::Align2::RIGHT_CENTER, if a.takes == Takes::Midi { "MIDI only" } else { "-" },
                       egui_daw::prop(10.5), pal.text_dim);
            }
            // MIDI: the first binding, short, with its controller's badge; the controllers and the
            // rest on its hover
            let binds: Vec<(Option<usize>, MidiSrc)> = self.midi_ctls.iter().enumerate()
                .flat_map(|(i, c)| c.map.iter().filter(|b| b.1 == a.t).map(move |b| (Some(i), b.0)))
                .chain(self.midi_any.iter().filter(|b| b.1 == a.t).map(|b| (None, b.0)))
                .collect();
            let mtext = match (a.takes, binds.first()) {
                (Takes::Keys, _) => String::new(),
                (_, None) => "-".to_owned(),
                (_, Some((_, s))) => short_src(*s),
            };
            let mut mx = p.text(egui::pos2(mr.left(), cy), egui::Align2::LEFT_CENTER, mtext, egui_daw::mono(10.5),
                                if binds.is_empty() { pal.text_dim } else { pal.number }).right();
            if let Some(&(Some(ci), _)) = binds.first() {
                let r = Rect::from_center_size(egui::pos2(0.0, cy), super::ctl_badge_size(&p, ci));
                let r = r.translate(egui::vec2(mx + 4.0 - r.left(), 0.0));
                super::ctl_badge(&p, r, ci);
                mx = r.right();
            }
            if binds.len() > 1 {
                p.text(egui::pos2(mx + 4.0, cy), egui::Align2::LEFT_CENTER, format!("+{}", binds.len() - 1), egui_daw::mono(10.5), pal.number);
            }
            if !binds.is_empty() {
                let lines: Vec<String> = binds.iter().map(|(ci, s)| format!("{}, on {}", s.text(), match ci {
                    Some(i) => format!("controller {} ({})", i + 1, self.midi_ctl_label(*i)),
                    None => "any controller".to_string(),
                })).collect();
                ui.interact(mr, egui::Id::unique(("input_midi", a.name)), egui::Sense::hover()).on_hover_text(lines.join("\n"));
            }
            let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(lr));
            if off {
                lui.disable();
            }
            let l = IconButton::new(&self.ic_record).fill().size(bw).active(listening).tint(MIDI_LEARN_COL)
                .show(&mut lui, &dim)
                .on_disabled_hover_text("Its section is switched off: switch it on to give this note a key")
                .on_hover_text(match (listening, a.takes) {
                    (true, _) => "Stop listening (Esc)",
                    (_, Takes::Midi) => "Listen: then move a knob, fader or wheel on a MIDI controller",
                    (_, Takes::Keys) => "Listen: then press a key to play this note",
                    (_, Takes::Fixed(_)) => "Listen: then press a key or a button on a MIDI controller",
                    (_, Takes::Both) => "Listen: then press a key to add it, or a key, button or knob on a MIDI controller",
                });
            if l.clicked() {
                if listening {
                    self.listen_stop();
                } else {
                    self.listen_start(a.t);
                }
            }
            resp.context_menu(|ui| self.input_menu(ui, a));
            view.rows.push((a.t, row, lr, drawn, mr));
            y += rh;
        }
        y + SECT_GAP
    }

    // A row's right-click: Listen, its keys as they ship or forgotten, and its MIDI as a control's own
    // menu has it.
    fn input_menu(&mut self, ui: &mut egui::Ui, a: &'static Act) {
        let listening = self.listen.is_some_and(|l| l.0 == a.t);
        if ui.add_enabled(switched_on(a.t), egui::Button::new(if listening { "Stop listening" } else { "Listen" })).clicked() {
            if listening {
                self.listen_stop();
            } else {
                self.listen_start(a.t);
            }
            ui.close();
        }
        if matches!(a.takes, Takes::Both | Takes::Keys) {
            let back = match a.keys {
                [] => "No key, as it ships".to_owned(),
                ks => format!("Back to {}", ks.iter().map(|c| c.text()).collect::<Vec<_>>().join(", ")),
            };
            if ui.add_enabled(!is_default(a.t), egui::Button::new(back)).clicked() {
                let before = file_text();
                let lost = reset(a.t);
                self.keys_lost(a.t, &lost, a.keys.first().copied());
                record(format!("Keys as they ship: {}", capital(a.label)), before);
                ui.close();
            }
            if ui.add_enabled(!chords(a.t).is_empty(), egui::Button::new("Forget its keys")).clicked() {
                let before = file_text();
                for c in chords(a.t) {
                    remove(a.t, c);
                }
                record(format!("Keys forgotten: {}", capital(a.label)), before);
                ui.close();
            }
        }
        if a.takes != Takes::Keys {
            ui.separator();
            self.midi_menu_items(ui, &[(a.t, "")]);
        }
    }

    pub(super) fn listen_start(&mut self, t: T) {
        let midi = act(t).is_some_and(|a| a.takes != Takes::Keys);
        self.listen = Some((t, midi));
        self.midi_learn = midi.then_some(t);
    }

    /// Whether a Listen waits for a key: what reads a key before the editor's pass does leaves it.
    pub fn listening(&self) -> bool {
        self.listen.is_some()
    }

    pub(super) fn listen_stop(&mut self) {
        if self.listen.take().is_some_and(|l| l.1) {
            self.midi_learn = None;
        }
    }

    // A note key section switched on or off, an undo step as a key changed is. A Listen on one of its
    // notes stops as it goes off, and a key of it held lets its note go: it no longer says which note
    // it plays.
    fn switch_notes(&mut self, row: usize, title: &str) {
        let before = file_text();
        let was = notes_on(row);
        NOTES_OFF.fetch_xor(1 << row, Relaxed);
        record(format!("{title} switched {}", if was { "off" } else { "on" }), before);
        if self.listen.is_some_and(|l| !switched_on(l.0)) {
            self.listen_stop();
        }
        let gone = {
            let mut k = super::live::keys();
            let held = k.held.len();
            k.held.retain(|h| !matches!(h, super::Held::Key(c) if note_of(*c).is_none()));
            k.held.len() != held
        };
        if gone {
            self.piano_reassign();
        }
    }

    // The status bar's word on the actions a key was taken from.
    fn keys_lost(&mut self, t: T, lost: &[T], c: Option<Chord>) {
        if let (Some(&l), Some(c)) = (lost.first(), c) {
            let more = if lost.len() > 1 { format!(", and from {} more", lost.len() - 1) } else { String::new() };
            self.say(Msg::KeyMoved, format!("{} moved to {} from {}{more}", c.text(), named(t), named(l)));
        }
    }

    /// A Listen, as a pass begins: the key it waits for, before anything else can hear it; and the end
    /// of one whose MIDI half was learned or stopped elsewhere, or whose tab has gone.
    pub(super) fn listen_poll(&mut self, ctx: &egui::Context) {
        let Some((t, midi)) = self.listen else { return };
        if self.prefs != Some(super::PrefsSection::Keys) || (midi && self.midi_learn != Some(t)) {
            self.listen_stop();
            return;
        }
        match listen_keys(ctx, is_note(t)) {
            Heard::Nothing => {}
            Heard::Stop => self.listen_stop(),
            // the system's own keys, a value's knob: the key goes nowhere, and the Listen waits on
            Heard::Key(c) if acts().any(|a| a.takes == Takes::Fixed(c)) => {}
            Heard::Key(c) => {
                if let Some(a) = act(t).filter(|a| matches!(a.takes, Takes::Both | Takes::Keys)) {
                    // a key the row has already changes nothing, and is no step
                    if !chords(t).contains(&c) {
                        let before = file_text();
                        let lost = assign(t, c);
                        self.keys_lost(t, &lost, Some(c));
                        record(format!("Key {}: {}", c.text(), capital(a.label)), before);
                    }
                    self.listen_stop();
                }
            }
        }
    }
}

