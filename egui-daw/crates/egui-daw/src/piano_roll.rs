//! A piano-roll note editor: a scrollable/zoomable pitch x time grid with a piano-keyboard
//! gutter, drawing notes as colored, labeled bars. Tool-agnostic like the timeline -- `pitch`
//! is just an integer row and each note carries its own color + label, so the caller decides
//! what a row means and how notes are identified (in SIDbase: one color/label per SID instrument).
//!
//! Editing: double-click to draw (hold the second click and drag right for a longer note), drag
//! either end to resize, click / rubber-band to select, drag the selection to move, arrow keys to
//! shift pitch (Shift = octave), Delete to remove. A note-off is a step of its own, whatever the
//! pitch: a faint wash down its column, put down and taken off with Ctrl+click and dragged sideways
//! to move it. A gate on, the gate opened again on what was already sounding, is a green wash down
//! its column, put down and taken off with Ctrl+click too. The widget
//! owns only view + selection state and returns `PianoEdit`s in note/step units; the caller applies
//! them to the document. Notes live on integer steps (one step == one grid column).
//!
//! With `hits` on it is a drum editor's view: a note the caller gives a row to (`PianoNote::hit`) is
//! a diamond on that row, and only those take the pointer.

use egui::{Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::clip_lane::{LoopGrab, LoopHold};
use crate::fan::{Fan, FanCfg, FanEntry};
use crate::theme::Palette;

/// One note. `pitch` is an integer row (higher = up); `start`/`len` are in grid steps. `color`/
/// `label` identify it (its instrument).
#[derive(Clone, Debug)]
pub struct PianoNote {
    pub id: u64,
    pub pitch: i32,
    pub start: f64,
    pub len: f64,
    /// How far after `start` the note sounds, in steps: its bar begins that much later. Drawn
    /// only -- `start` stays the step it is on, which every gesture moves it by.
    pub late: f64,
    pub color: Color32,
    pub label: String,
    /// The label is not this note's own: it describes what the note inherits from whatever it
    /// continues. Drawn faint, so it reads as borrowed rather than as something set here.
    pub label_faint: bool,
    /// No authored end: the note is a bare trigger and `len` is how long it happens to keep
    /// sounding, not a length anyone chose. Drawn as a one-step head with a dim tail, so it
    /// reads as the trigger it is while still showing how far it carries. Only the head is the
    /// note under the pointer: the tail is grid, so another note can be drawn on it.
    pub open: bool,
    /// How loud the note is, as `(steps from its start, 0..1)` in step order, drawn as its tail's
    /// strength between them: an open note's tail, and a note with an end the part past `len` --
    /// its release -- out to the last point. Empty draws an open note's tail at full strength and
    /// no release.
    pub tail: Vec<(f64, f32)>,
    /// No new attack at its start: it continues what was already sounding, at its own pitch. Drawn
    /// joined to what came before instead of as a note struck on its own.
    pub joined: bool,
    /// The note it continues from, by id. The connection is drawn out of that note's own
    /// connect socket, so the line starts where the gesture that made it starts. None when
    /// nothing before it is on screen, which is drawn as coming in from off the left rather than
    /// as a line to nowhere.
    pub from: Option<u64>,
    /// It is reached by a slide rather than struck: the steps the pitch takes to arrive. `None`
    /// on a note that simply continues at its own pitch.
    pub lead: Option<f64>,
    /// The row it is drawn on while the roll shows hits (`PianoRoll::hits`), as a hit: a diamond of
    /// a fixed width where it sounds, whatever its pitch and length. None for a note that is not one,
    /// which the roll then draws dimmed and leaves alone.
    pub hit: Option<i32>,
}

/// One thing sitting on a step of the command lane. The widget knows nothing about opcodes: the
/// caller says how each mark reads (`tag`, `detail`) and draws, so a command, a note's velocity
/// and whatever comes next are one kind of object here.
///
/// The lane is `PianoRoll::lane_rows` rows, and a mark stands in one of them; marks on the same
/// step of the same row split its column between them, in the order given.
#[derive(Clone, Debug)]
pub struct LaneMark {
    /// Stable while the mark exists -- the focus, the drag and the fanned row are all named by it.
    pub id: u64,
    /// Window-relative step.
    pub step: i64,
    /// The lane row it stands in, from the top.
    pub row: usize,
    pub color: Color32,
    /// Short, drawn on the mark itself: 3 characters at most survive a narrow slot.
    pub tag: String,
    /// A name written on the block, under its tag and operands, so a run of marks reads at a glance:
    /// down the block, five characters to its height and the rest cut; across, once what shows down
    /// fits across at the same size, the rest cut at the right, and larger once the whole of it fits.
    /// Empty for none.
    pub name: String,
    /// What it says when there is room, or under the pointer. One line.
    pub detail: String,
    /// `(value, min, max)` for a mark that is a value on one axis: drawn at its height and
    /// dragged vertically. `None` for one that is not -- a packed word has no axis and drawing it
    /// on one would be a lie about what the number is.
    pub scalar: Option<(u8, u8, u8)>,
    /// Everything the mark holds, named. Drawn on the mark and dragged there wherever its column
    /// is wide enough to read a row -- the same operands the caller's gutter offers, at the place
    /// the composer is already pointing.
    pub fields: Vec<MarkField>,
    /// It stands here from outside what the roll edits: the caller keeps it elsewhere and shows it
    /// where it falls. Edited like any other mark, and outlined dashed, so it reads as visiting
    /// rather than as the clip's own.
    pub outside: bool,
    /// It belongs to its step -- a note's own value, say: a drag sets its value and never moves
    /// it, and a selection it is in moves without it.
    pub fixed: bool,
}

/// One named operand of a [`LaneMark`], as the mark draws and edits it.
#[derive(Clone, Debug)]
pub struct MarkField {
    /// What the number is. Cut to the row's width rather than wrapped.
    pub label: String,
    pub value: u8,
    pub min: u8,
    pub max: u8,
    /// Drawn in hex, a digit for each four bits the range spans.
    pub hex: bool,
}

impl MarkField {
    /// The value as the mark draws it.
    pub fn text(&self) -> String {
        match (self.hex, self.max) {
            (false, _) => self.value.to_string(),
            (true, 0..=15) => format!("{:X}", self.value),
            (true, _) => format!("{:02X}", self.value),
        }
    }
}

/// Lines drawn over the notes, in pitch rows (a whole number is a row's middle, where a note's bar
/// is struck through), and the points that shape them. What a line follows and what a point stores
/// are the caller's -- the widget draws the lines it is handed and reports what the pointer did.
/// While [`PianoRoll::path_edit`] is off only a line that moves is drawn, since a flat one says
/// nothing its note's bar does not, and nothing on it takes the pointer.
#[derive(Clone, Debug, Default)]
pub struct PitchPath {
    /// Each as `(step, pitch)` vertices, in step order.
    pub lines: Vec<Vec<(f64, f32)>>,
    pub points: Vec<PointDot>,
    /// Lines drawn faintly behind the lines while they are edited, as the lines are: what the
    /// caller's lines stand for -- what was played, say -- to judge them against. Never taken hold of.
    pub reference: Vec<Vec<(f64, f32)>>,
}

/// What plays around the clip being edited, in the roll's own steps and rows: drawn dimmed behind
/// it and never edited here, so what comes before and after it can be followed while it is edited.
/// A click on one of the `spans` asks the caller to edit that one instead (`PianoEdit::OpenAround`).
#[derive(Clone, Debug, Default)]
pub struct Around {
    /// Only their pitch, start, length, colour and `hit` are read, and their `id` is the id of the
    /// span they belong to.
    pub notes: Vec<PianoNote>,
    /// Pitch lines, as a [`PitchPath`]'s are -- the caller hands only the ones that move.
    pub lines: Vec<Vec<(f64, f32)>>,
    /// Each thing around as (the caller's id for it, its first step, one past its last, its name).
    pub spans: Vec<(u64, f64, f64, String)>,
    /// What the lane's rows hold around it, drawn dimmed in their rows outside the clip and never
    /// taken hold of: their step, row, colour, tag, value and `outside` are read.
    pub marks: Vec<LaneMark>,
    /// Shadow notes: notes that sound beside the clip's own, in it as around it -- another voice's,
    /// say -- drawn as dashed outlines in their own colour under the clip's notes, and while the roll
    /// shows hits a hit as a faint diamond in it and the rest dimmed, taking nothing. Only their
    /// pitch, start, length, `late`, colour, `hit` and `label` (what the pointer resting on one shows)
    /// are read, and their `id` is the caller's for what they belong to. A click on one, where nothing of the
    /// clip's own is, asks the caller to edit that instead (`PianoEdit::OpenAround`): at once outside
    /// the clip, and inside it once the time a double-click takes has passed, since a double-click
    /// there draws a note on the clip, over the shadow.
    pub shadows: Vec<PianoNote>,
    /// Ghost notes: what the clip's own notes play beside the pitch they are written at -- an
    /// arpeggio's notes, say -- drawn as the shadow notes are, in their own colour and faintly filled,
    /// and never taken hold of. Only their pitch, start, length, `late` and colour are read.
    pub ghosts: Vec<PianoNote>,
}

/// One point of a [`PitchPath`]. Its id must stay the same for as long as a drag holds it.
#[derive(Clone, Debug)]
pub struct PointDot {
    pub id: u64,
    pub step: i64,
    /// In pitch rows, as the lines are.
    pub value: f32,
    /// Drawn where the caller's model has a corner without a point stored there: dragged like any
    /// other, which is the caller's cue to store one, and with no remove of its own.
    pub derived: bool,
    /// What it reads while under the pointer or in hand.
    pub label: String,
    /// Stands where the caller has nothing for it to apply to: drawn in the warning colour, and
    /// shown while the lines are not being edited too, so it is never out of sight while stored.
    pub warn: bool,
    /// The note it belongs to, by the note's id: a note picked takes its points with it.
    pub owner: Option<u64>,
}

/// An edit the caller should apply to the document, in step units.
#[derive(Clone, Debug)]
pub enum PianoEdit {
    /// Draw a new note.
    Draw { pitch: i32, start: i64, len: i64 },
    /// Notes drawn by a Shift+double-click held and moved: one a step long on every step the pointer
    /// went over, as `(start, pitch)` in step order, each at the pitch it was last drawn at there.
    DrawSteps { notes: Vec<(i64, i32)> },
    /// Shift a set of notes by a pitch delta and a time delta (steps). `ids` = current trigger ids.
    /// `points` are the pitch lines' points picked with them, which go as far and as many rows.
    /// With `copy` (Alt held as a drag ends) they stay, and a copy of each goes there instead.
    Move { ids: Vec<u64>, dpitch: i32, dstart: i64, points: Vec<u64>, copy: bool },
    /// Resize a set of notes by `delta` steps on the dragged side (all selected move together).
    Resize { ids: Vec<u64>, left: bool, delta: i64 },
    /// Remove a set of notes, and the points picked with them.
    Delete { ids: Vec<u64>, points: Vec<u64> },
    /// Copy a set of notes to the caller's clipboard.
    Copy { ids: Vec<u64> },
    /// Paste the caller's clipboard.
    Paste,
    /// Scrub the ruler: seek playback to this absolute beat.
    Seek { tick: f64 },
    /// Double click on the ruler: start playback from this absolute beat, as a double click on the
    /// timeline's ruler does. The presses before it have already scrubbed there.
    PlayFrom { tick: f64 },
    /// A loop point, or the band between them, dragged on the ruler's upper half, as on the
    /// timeline's (`loop_marks`): all three points (start, loop-back, end), in ticks from the song's
    /// start, each time one of them moves.
    SetLoop { start: f64, repeat: f64, end: f64 },
    /// Double click on the loop's band: switch it on or off.
    ToggleLoop,
    /// The ruler was right-clicked, `at` the tick there, on the grid as a loop point lands: what it
    /// offers is the caller's, at the pointer.
    RulerMenu { at: f64 },
    /// A lane mark was dragged to a new value on its own axis.
    SetMark { id: u64, value: u8 },
    /// Lane marks dragged sideways -- from anywhere on one but its operand rows and its remove
    /// button, and on a value's bar by a drag that starts sideways: the selection, when the mark
    /// pressed is in it, else that mark alone, and never a `fixed` one. `ids` are the marks as they
    /// stood at the press, and every one goes `delta` steps on from there -- or, with `copy` (Alt
    /// held), stays and a copy of it goes there. `row` is the lane row the pointer is over, which a
    /// caller may move them onto. Emitted each time any of these changes, so the caller puts its
    /// marks back and lays them down again from where they started; `delta` 0 without `copy`, on
    /// the pressed mark's own row, is where they started. A caller that cannot lay them all down
    /// keeps the last that it could, and re-selects them where they land (`select_marks`).
    MoveMarks { ids: Vec<u64>, delta: i64, copy: bool, row: usize },
    /// A mark's own remove button was clicked: take this off its step.
    RemoveMark { id: u64 },
    /// One of a mark's own operand rows was dragged. `slot` indexes `fields`.
    SetMarkField { id: u64, slot: usize, value: u8 },
    /// Double-click on empty lane space: the caller offers what may be put on this step of this
    /// lane row.
    OpenOps { step: i64, row: usize },
    /// A connection was dragged out of a note's right-edge socket and dropped on the note it can
    /// land on, or on nothing. `at` is where it was let go, which is where the caller should ask
    /// what the connection means -- that being its decision, not the widget's.
    Link { from: u64, to: Option<u64>, at: Pos2 },
    /// A connection dragged out of a note's right-edge socket was let go over open grid.
    Unlink { from: u64 },
    /// The note grid was right-clicked. `ids` are the notes a menu there is about: on a note the
    /// selection, which the note is in by now, and on empty grid none.
    NoteMenu { ids: Vec<u64>, at: Pos2 },
    /// A lane mark was right-clicked: `id`, and `ids` the marks a menu there is about, the lane's
    /// selection, which that mark is in by now.
    MarkMenu { id: u64, ids: Vec<u64>, at: Pos2 },
    /// The keyboard's connect: every selected note, to whatever comes before it. `kind` is the
    /// caller's own (T and G here), since the widget does not know what a connection means.
    LinkKeys { ids: Vec<u64>, kind: char },
    /// Shift+Q: every selected note back on its step -- whatever puts one off it (`PianoNote::late`)
    /// is the caller's to take away.
    Quantize { ids: Vec<u64> },
    /// The socket on the left edge of a note with nothing before it on screen (`from` is `None`)
    /// was clicked: what it continues comes before the view, so there is nothing to drag from, and
    /// the caller asks at `at` what the connection means.
    LinkIn { id: u64, at: Pos2 },
    /// One of the [`Around`] spans, or one of its shadow notes, was clicked: edit that one instead.
    /// The roll has already let go of everything it held about the one it was editing (`let_go`).
    OpenAround { id: u64 },
    /// Left or Right (`next`) found no note past the one picked, or past the cell with none picked:
    /// the caller may go on into what comes before or after, and pick a note there (`land_on`).
    StepOut { next: bool },
    /// A press on a pitch line where no point is: put one there, at the line's own value on that
    /// step, so nothing moves until it is dragged. The press goes on to hold the point once the
    /// caller has put it down, so the add and the drag after it are one gesture.
    AddPoint { step: i64, value: f32 },
    /// A point dragged, both ways, every frame it moves: `value` is the pitch row under the
    /// pointer, whole unless Shift is held. The caller folds the drag into one undo step when the
    /// pointer comes up.
    MovePoint { id: u64, step: i64, value: f32 },
    /// A point's remove button, or a double-click on the point -- the gesture that adds one.
    RemovePoint { id: u64 },
    /// Several points dragged together, by one of them: `ids` as they stood at the press, each
    /// `dstep` steps and `dvalue` rows on from there (whole rows unless Shift is held), the one
    /// pressed landing on the grid. Emitted each time either changes, so the caller lays them all
    /// down again from where they started -- and keeps the last that all could land.
    MovePoints { ids: Vec<u64>, dstep: i64, dvalue: f32 },
    /// A click with the gate's keys on a step of the grid (`RollMods::gate`): a note-off there, or
    /// with `on` a gate on, or the one of them standing there taken off. The caller says what a
    /// step can take: one that starts a note takes neither.
    Gate { step: i64, on: bool },
    /// A note-off's column dragged to another step, emitted on release.
    MoveOff { from: i64, to: i64 },
    /// A note was double-clicked: the caller opens whatever the note stands for.
    OpenNote { id: u64 },
}

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Left,
    Right,
    Body,
}

enum Drag {
    Band { anchor: Pos2 },
    // `base` is the start of the note the press was on, which is what lands on the grid.
    Move { anchor: Pos2, base: f64 },
    Resize { id: u64, left: bool },
    // A note-off's column: the step it stands on and the x of the press.
    Off { from: i64, x0: f32 },
}

/// What the roll's keys set off in a pass (`PianoRoll::key_acts`): the picked notes a semitone or an
/// octave up or down, a step earlier or later, deleted, tied or glided to the note before, and put
/// back on their steps; the note before or after them picked instead, or the run picked a note
/// longer or shorter; and every note picked.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct PianoKeys {
    pub up: bool,
    pub down: bool,
    pub oct_up: bool,
    pub oct_down: bool,
    pub earlier: bool,
    pub later: bool,
    pub prev: bool,
    pub next: bool,
    pub sel_prev: bool,
    pub sel_next: bool,
    pub delete: bool,
    pub tie: bool,
    pub glide: bool,
    pub quantize: bool,
    pub select_all: bool,
}

impl PianoKeys {
    /// The keys as the roll ships them: Up and Down a semitone, with Shift an octave; Left and Right
    /// alone, with Shift, and with Alt+Shift a step; Delete or Backspace; Shift+T, Shift+G and
    /// Shift+Q; Ctrl+A.
    pub fn as_they_ship(i: &egui::InputState) -> PianoKeys {
        let shift = i.modifiers.shift;
        let (up, down) = (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown));
        let (left, right) = (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight));
        let (bare, shifted) = (i.modifiers.is_none(), i.modifiers.matches_exact(egui::Modifiers::SHIFT));
        let stepped = i.modifiers.matches_exact(egui::Modifiers::ALT | egui::Modifiers::SHIFT);
        PianoKeys {
            up: up && !shift,
            down: down && !shift,
            oct_up: up && shift,
            oct_down: down && shift,
            earlier: stepped && left,
            later: stepped && right,
            prev: bare && left,
            next: bare && right,
            sel_prev: shifted && left,
            sel_next: shifted && right,
            delete: i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
            tie: shift && i.key_pressed(egui::Key::T),
            glide: shift && i.key_pressed(egui::Key::G),
            quantize: shift && i.key_pressed(egui::Key::Q),
            select_all: i.modifiers.command && i.key_pressed(egui::Key::A),
        }
    }
}

pub struct PianoRoll {
    pub px_per_beat: f32, // horizontal zoom (ctrl+wheel)
    pub row_h: f32,       // vertical zoom -- pixels per semitone (ctrl+shift+wheel)
    pub scroll_beats: f64,
    pub top_pitch: f32, // pitch value sitting at the top edge of the grid
    pub beats_per_bar: u32,
    pub group: u32, // the grid's middle level in beats, as `LaneView::group`
    pub gutter_w: f32, // piano-keyboard column width
    pub pitch_lo: i32,
    pub pitch_hi: i32,
    /// The pitch value that is a C-0: what the keyboard gutter and the row shading count from.
    pub key_origin: i32,
    selected: Vec<u64>,
    drag: Option<Drag>,
    draw_new: Option<(i32, i64)>,     // in-flight double-click note (pitch, start step)
    // in-flight Shift+double-click stroke: the (step, pitch) drawn so far, latest last, and where the
    // pointer was the frame before
    scribble: Option<(Vec<(i64, i32)>, Pos2)>,
    last_press: Option<(f64, Pos2)>,  // previous primary press, for the widget's own double-press test
    opened_at: Option<(f64, Pos2)>,   // the click that last opened what plays around: (time, where)
    // A click on a shadow note inside the clip, waiting out the double-click time before it asks for
    // the shadow's (`Around::shadows`): its id, the time of the press that began the click, and the
    // pass the roll last drew it in.
    shadow_click: Option<(u64, f64, u64)>,
    panning: bool,   // a middle-mouse pan drag is in progress
    scrubbing: bool, // a primary-drag that started in the ruler is seeking
    loop_drag: Option<LoopHold>, // a press on the loop's points or band, held
    lane_drag: Option<u64>,        // mark locked at the start of a value-drag (only its value changes)
    // Marks being moved to other steps: the step the press was on and its x. What moves is
    // `lane_group`, the marks as they stood at the press, and `lane_sent` the (delta, copy, row)
    // last reported, so a frame that changes none of them reports nothing.
    lane_move: Option<(i64, f32)>,
    lane_group: Vec<u64>,
    lane_sent: (i64, bool, usize),
    // The marks selected, by id: a click, a Shift+click or a band in the lane. What Ctrl+C takes and
    // what a drag of one of them moves.
    lane_sel: Vec<u64>,
    // A band being dragged out from empty lane space: where the press was.
    lane_band: Option<Pos2>,
    /// The rows the lane under the grid shows, each a strip the caller fills with one kind of mark
    /// (`LaneMark::row`). The lane grows a row at a time past the height one row is given alone.
    pub lane_rows: usize,
    /// Each row's name, drawn faintly at its left end.
    pub lane_labels: Vec<String>,
    /// The lane takes the roll's room under the ruler, and the note grid gives up its own.
    pub lane_fill: bool,
    /// The lane's rows a third of their height: still seen, while the note grid takes the room.
    pub lane_small: bool,
    last_rows: Vec<Rect>,
    // A press on a value's bar waiting for its first motion to say what it is: (mark, its step, the
    // press). Sideways it becomes `lane_move`, up or down `lane_drag`.
    lane_pending: Option<(u64, i64, Pos2)>,
    // An operand row locked at the start of a drag: (mark, slot, the x it was pressed at, the
    // value it held then). The value is relative to the press, so the row keeps its own base.
    lane_field: Option<(u64, usize, f32, u8)>,
    lane_focus: Option<(i64, Option<u64>)>, // the step, and the mark on it, the gutter is editing
    cell: Option<(i64, i32)>,      // the note grid's last click, (step, pitch): where a paste goes
    // The run Shift+Left and Shift+Right last picked: the note it grew from, its far end, and the
    // selection it made, which a selection made any other way is not.
    key_range: Option<(u64, u64, Vec<u64>)>,
    key_landed: Option<u64>, // the note Left or Right, with or without Shift, landed on this pass
    land_next: Option<u64>,  // a note the caller asked the next pass to land on (`land_on`)
    lane_fan: Fan,                 // the crowded-cluster row over the command lane
    // The note grid as last drawn, for a caller that needs to aim at it. The roll's position
    // depends on everything stacked above it, so a caller pinning a coordinate of its own goes
    // quietly wrong whenever that stack changes -- read it from here instead.
    last_grid: Rect,
    // The command lane's gutter, for the same reason: the caller draws the focused mark's own
    // editor into it, since only the caller knows what its operands mean.
    last_gutter: Rect,
    // Where each mark was drawn, and the column that picks it. Same reason again: a caller that
    // aims at a mark by pinning a pixel drifts the moment anything above the lane changes.
    last_marks: Vec<(u64, Rect)>,
    // The marks around the clip drawn this frame: (index into `Around::marks`, its block).
    last_around_marks: Vec<(usize, Rect)>,
    // The operand rows a mark drew, by (mark, slot): a caller aiming at one by pixel would drift
    // with the zoom that decides whether they are drawn at all.
    last_fields: Vec<(u64, usize, Rect)>,
    // The remove buttons the marks drew, for the same reason.
    last_dels: Vec<(u64, Rect)>,
    // The names the marks wrote: where, whether across, and at what size.
    last_names: Vec<(u64, Rect, bool, f32)>,
    last_fan: Option<crate::fan::FanRow>,
    // The callout as painted: which mark it stands for and the text it carries.
    last_callout: Option<(u64, String)>,
    // Where the note bars were drawn, for a caller aiming at one.
    last_notes: Vec<(u64, Rect)>,
    last_links: Vec<(u64, Rect)>,
    last_ins: Vec<(u64, Rect)>,
    last_grips: Vec<(u64, bool, Rect)>,
    // The [`Around`] notes and spans as drawn, by the span's id.
    last_around: Vec<(u64, Rect)>,
    last_spans_around: Vec<(u64, Rect)>,
    // The shadow notes as drawn, by index into `Around::shadows`, and the one a click would open.
    last_shadows: Vec<(usize, Rect)>,
    hot_shadow: Option<usize>,
    // What the connections drew: the faint span a slide covers, and the notes drawn joined.
    last_ramps: Vec<(u64, Rect)>,
    last_joins: Vec<u64>,
    // Each connection as drawn: (note, where it leaves the note it continues from, where it lands,
    // whether the slide runs past the note's own end).
    last_conns: Vec<(u64, Pos2, Pos2, bool)>,
    last_spans: Vec<(u64, Rect)>,
    // A connection being dragged out of a note's right-edge socket: (from, where the pointer is).
    link_drag: Option<(u64, Pos2)>,
    last_lane: Rect,
    // The fine gear's state on the value drag in hand (`geared`): where the pointer was last
    // frame, and how far the value has fallen behind it.
    gear_last: Option<Pos2>,
    gear_off: egui::Vec2,
    /// The pitch lines are being edited: every one is drawn with its points, and a press on one
    /// is theirs before the note under it hears of it. A switch the caller shows, as Bitwig does,
    /// so the lines are out of the way of note editing while it is off.
    pub path_edit: bool,
    /// The notes with a row to be drawn on as hits (`PianoNote::hit`) are diamonds there, and the only
    /// notes the pointer and the keys take: picked, moved in time -- never in pitch, which a diamond
    /// does not show -- deleted, copied and opened. Nothing is drawn, resized or connected, every other
    /// note is drawn dimmed, and the pitch lines are not drawn, though a note picked still takes its
    /// points with it.
    pub hits: bool,
    // The point in hand, and whether the pointer has moved off the press yet.
    point_drag: Option<(u64, bool)>,
    // The points picked, by id: clicked, Shift+clicked, banded, or carried by a note picked. A drag
    // of one of several moves them all, and a picked note's drag takes them along.
    point_sel: Vec<u64>,
    // Where points were last picked by a gesture that picks several (`point_pick`), and a count that
    // moves on with each.
    point_pick: Option<(u64, f64, f32)>,
    point_picks: u64,
    last_reference: Vec<Vec<Pos2>>,
    // A drag of several points: their ids at the press, the press, the step of the one pressed,
    // and the (steps, rows) last reported.
    point_group: Option<(Vec<u64>, Pos2, i64, (i64, f32))>,
    // The step a press just asked for a point on: taken hold of once the caller has put it there.
    point_pending: Option<i64>,
    last_points: Vec<(u64, Rect)>,
    last_point_dels: Vec<(u64, Rect)>,
    last_point_lines: Vec<Vec<Pos2>>,
    /// The roll reads the keyboard -- arrows, Delete, Shift+T/G and the clipboard. A caller with
    /// other things on screen that take those keys says which of them the composer is working in.
    pub keys: bool,
    /// What the keys set off this pass, for a caller whose keys are its composer's to choose: the
    /// roll reads these in place of its own keys for the pass. None, it reads them as they ship.
    pub key_acts: Option<PianoKeys>,
    /// The modifier keys its mouse gestures take.
    pub mods: crate::RollMods,
    /// What is put down, moved or resized lands on the grid as it is drawn: every step while every
    /// step's line is, and the lines still standing once the zoom has thinned them, as the
    /// timeline's do. Off, on any step.
    pub snap: bool,
    /// Keys lit on the keyboard, by pitch, in the colour given: what is sounding, say. The
    /// caller's to decide; the widget only draws them.
    pub lit: Vec<(i32, Color32)>,
    /// Keys the caller marks as the range something plays, by pitch, each with what to print on it
    /// (the computer key that plays it, say): drawn lighter, lettered, and barred along their span.
    pub key_marks: Vec<(i32, String)>,
    // A press on the keyboard holds the key under the pointer, following it across the keys until
    // the button lets go: `pressed_key`.
    key_held: bool,
    pressed_key: Option<i32>,
    // What the gesture in hand would sound: `audition`.
    audition: Option<(Option<u64>, i32)>,
    /// The loop's start, loop-back and end points, in ticks from the song's start, and whether it
    /// is on: drawn on the ruler as the timeline draws them (`clip_lane::paint_ruler_loop`), and
    /// taken hold of on its upper half as there (`PianoEdit::SetLoop`, `ToggleLoop`). None draws
    /// nothing, and the whole ruler is the playhead's.
    pub loop_marks: Option<(f64, f64, f64, bool)>,
    // The keys as drawn, by pitch, and the mark beside the one the pointer's row names.
    last_keys: Vec<(i32, Rect)>,
    last_hover_key: Option<(i32, Rect)>,
    // The note-off and gate on columns as drawn, by step.
    last_offs: Vec<(i64, Rect)>,
    last_ons: Vec<(i64, Rect)>,
    // Each note's label as drawn: its text, the span it is written across, and where the text is;
    // and each run of it, where it steps round a socket.
    last_note_text: Vec<(u64, String, Rect, Rect)>,
    last_note_runs: Vec<(u64, Rect)>,
    // The grid's lines as drawn: (tick from the song's start, x, a bar line), and the bar numbers.
    last_lines: Vec<(f64, f32, bool)>,
    last_labels: Vec<(f64, f32)>,
}

impl Default for PianoRoll {
    fn default() -> Self {
        Self::new()
    }
}

const RULER_H: f32 = 16.0;
const LANE_H: f32 = 84.0; // bottom command-lane strip height, at its least
// A lane row, where it has several: a mark's tag and two operand rows stand in it, so a command's
// numbers are edited where it stands in every row.
const LANE_ROW_H: f32 = 50.0;
// Pixels per semitone. One pair, used by the ctrl+shift wheel and by `frame_pitches`: a fit that
// could exceed what the wheel allows would be undone by the first nudge of the zoom.
const ROW_H_MIN: f32 = 4.0;
const ROW_H_MAX: f32 = 40.0;
// A mark's slot has to be at least this wide to be worth aiming at; narrower than this and the
// mark becomes a candidate for the fanned row instead.
const MARK_AIMABLE_PX: f32 = 12.0;
// A mark's tag band, along the top of the block it fills. Its operand rows stand under it.
const MARK_TAG_H: f32 = 12.0;
// Narrower than this and a mark draws no name.
const MARK_NAME_MIN_W: f32 = 20.0;
// An operand row on the mark itself. It needs this much width to read as "<name> <value>" rather
// than as two clipped fragments, and this much height to be aimed at -- under either, the mark
// draws its tag alone and the gutter is the way in.
const FIELD_MIN_W: f32 = 38.0;
const FIELD_H: f32 = 13.0;
// An operand drag runs left/right, along the row, and is relative to where it was pressed. The
// axis is the row's own shape: a field laid out horizontally reads as one, and taken up/down it
// costs seconds of working out which way to pull. Up/down stays the mark's axis, which is a bar
// standing on the lane's floor and reads as one.
// A whole range takes about this far, with a floor so a narrow one is not hair-triggered.
const FIELD_TRAVEL_PX: f32 = 140.0;
const FIELD_MIN_PER_PX: f32 = 0.25;
// The remove button on a mark, at the top-right of its block. What can be added must be removable
// where it was added: putting a mark down is a double-click and a pick, and a removal reached only
// through the picker's own "(none)" row is a thing you have to already know is there. It needs the
// block to hold the tag and the button side by side.
const MARK_DEL_W: f32 = 10.0;
const MARK_DEL_MIN_W: f32 = 34.0;
// A connection's sockets -- a note's end's, and a clip's first note's at its start: a quarter of
// a step's column, with a floor so they stay clickable, and a cap, since a control does not get
// more usable past a point. The values a note carries -- its velocity, the commands on its steps --
// are the command lane's rows only: handles over the note or sockets on its top edge would draw the
// same thing twice.
const SOCKET_MIN: f32 = 7.0;
const SOCKET_MAX: f32 = 22.0;
// A note's grips: the first and the last pixels of its bar, where a press takes hold of its start
// or its end. They win over the sockets, which stand clear of them -- on the ends themselves the
// sockets would leave a press almost nowhere to land.
const GRIP_W: f32 = 5.0;
// The outline of a tail, against its note's colour: seen where the tail has faded to nothing, and
// no more than that.
const TAIL_EDGE: f32 = 0.35;
// A point on a pitch line: a circle this wide, aimed at with a few pixels to spare.
const POINT_R: f32 = 4.0;
// A hit's diamond, as wide as it is tall: its row's height, kept between these so it can still be
// aimed at zoomed out and does not swell into a block zoomed in.
const HIT_MIN: f32 = 6.0;
const HIT_MAX: f32 = 16.0;
// How long a click on a shadow note inside the clip waits from its press for a second one, which
// makes it a double-click that draws there instead, in seconds. egui's double-click time, 0.3,
// feels sluggish, since most people double-click quite fast; never longer.
const SHADOW_WAIT: f64 = 0.2;
// How far off a pitch line a press still lands on it. Less than half a row at the default zoom,
// so the bar a line strikes through keeps a strip above and below it for the note's own drag.
const PATH_REACH: f32 = 3.5;

// How far `q` is from the segment a-b.
fn seg_dist(q: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((q - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    q.distance(a + ab * t)
}

// A line's value at `x`, between the vertices either side; the later of two that share an x, which
// is where a jump lands.
fn line_at(line: &[(f64, f32)], x: f64) -> Option<f32> {
    let k = line.iter().rposition(|v| v.0 <= x)?;
    Some(match line.get(k + 1) {
        Some(b) if b.0 > line[k].0 => line[k].1 + (b.1 - line[k].1) * ((x - line[k].0) / (b.0 - line[k].0)) as f32,
        _ => line[k].1,
    })
}

// Which rows are black keys, counted from the pitch the caller calls C-0 (`key_origin`). The
// widget cannot know that: a pitch is just an integer row here, and in SIDbase note index 1 is
// C-0 -- taken raw, every key comes out a semitone off and the shading lands on the wrong rows.
fn is_black(pitch: i32, origin: i32) -> bool {
    matches!((pitch - origin).rem_euclid(12), 1 | 3 | 6 | 8 | 10)
}

// The corners of the diamond a hit is drawn as, in `r`.
fn diamond(r: Rect) -> Vec<Pos2> {
    vec![r.center_top(), r.right_center(), r.center_bottom(), r.left_center()]
}

// Readable ink over an arbitrary note fill.
fn ink_on(bg: Color32) -> Color32 {
    let l = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    if l > 140.0 { Color32::from_gray(20) } else { Color32::from_gray(235) }
}

impl PianoRoll {
    pub fn new() -> Self {
        Self {
            px_per_beat: 24.0,
            row_h: 11.0,
            scroll_beats: 0.0,
            top_pitch: 84.0, // ~C7, a bay above the usual bass/lead range
            beats_per_bar: 4,
            group: 1,
            gutter_w: 46.0,
            pitch_lo: 1,
            pitch_hi: 95,
            key_origin: 0,
            selected: Vec::new(),
            drag: None,
            draw_new: None,
            scribble: None,
            last_press: None,
            opened_at: None,
            shadow_click: None,
            panning: false,
            scrubbing: false,
            loop_drag: None,
            lane_drag: None,
            lane_move: None,
            lane_group: Vec::new(),
            lane_sent: (0, false, 0),
            lane_sel: Vec::new(),
            lane_band: None,
            lane_rows: 1,
            lane_labels: Vec::new(),
            lane_fill: false,
            lane_small: false,
            last_rows: Vec::new(),
            lane_pending: None,
            lane_field: None,
            lane_focus: None,
            cell: None,
            key_range: None,
            key_landed: None,
            land_next: None,
            lane_fan: Fan::new(),
            last_grid: Rect::ZERO,
            last_gutter: Rect::ZERO,
            last_marks: Vec::new(),
            last_around_marks: Vec::new(),
            last_fields: Vec::new(),
            last_dels: Vec::new(),
            last_names: Vec::new(),
            last_fan: None,
            last_callout: None,
            last_notes: Vec::new(),
            last_links: Vec::new(),
            last_ins: Vec::new(),
            last_grips: Vec::new(),
            last_around: Vec::new(),
            last_spans_around: Vec::new(),
            last_shadows: Vec::new(),
            hot_shadow: None,
            last_ramps: Vec::new(),
            last_joins: Vec::new(),
            last_conns: Vec::new(),
            last_spans: Vec::new(),
            link_drag: None,
            last_lane: Rect::ZERO,
            gear_last: None,
            gear_off: egui::Vec2::ZERO,
            path_edit: false,
            hits: false,
            point_drag: None,
            point_sel: Vec::new(),
            point_pick: None,
            point_picks: 0,
            last_reference: Vec::new(),
            point_group: None,
            point_pending: None,
            last_points: Vec::new(),
            last_point_dels: Vec::new(),
            last_point_lines: Vec::new(),
            keys: true,
            key_acts: None,
            mods: crate::RollMods::default(),
            snap: true,
            lit: Vec::new(),
            key_marks: Vec::new(),
            key_held: false,
            pressed_key: None,
            audition: None,
            loop_marks: None,
            last_keys: Vec::new(),
            last_hover_key: None,
            last_offs: Vec::new(),
            last_ons: Vec::new(),
            last_note_text: Vec::new(),
            last_note_runs: Vec::new(),
            last_lines: Vec::new(),
            last_labels: Vec::new(),
        }
    }

    /// The keyboard's keys as drawn this frame, by pitch: only those in view and in range.
    pub fn key_rects(&self) -> &[(i32, Rect)] {
        &self.last_keys
    }

    /// The note-off columns drawn this frame, by step: the part of each in view.
    pub fn off_rects(&self) -> &[(i64, Rect)] {
        &self.last_offs
    }

    /// The gate on columns drawn this frame, by step: the part of each in view.
    pub fn on_rects(&self) -> &[(i64, Rect)] {
        &self.last_ons
    }

    /// Each note's label as drawn this frame: its text, the span it is written across -- the note's
    /// bar and, where it has one, its tail or release -- and the rect the text itself takes.
    pub fn note_texts(&self) -> &[(u64, String, Rect, Rect)] {
        &self.last_note_text
    }

    /// Each run of a note's label drawn this frame, by note: one, or two where it steps round the
    /// connect socket on the note's end.
    pub fn note_text_runs(&self) -> &[(u64, Rect)] {
        &self.last_note_runs
    }

    /// The notes selected, by id.
    pub fn selection(&self) -> &[u64] {
        &self.selected
    }

    /// The grid's lines drawn this frame, as (tick from the song's start, x, whether a bar line),
    /// and the bar numbers the ruler printed, as (tick, x).
    pub fn grid_lines(&self) -> &[(f64, f32, bool)] {
        &self.last_lines
    }
    pub fn bar_labels(&self) -> &[(f64, f32)] {
        &self.last_labels
    }

    /// The keyboard's key held down by the pointer, by pitch: pressed on the keyboard and followed
    /// across it while the button is down. The caller sounds it.
    pub fn pressed_key(&self) -> Option<i32> {
        self.pressed_key
    }

    /// The note the gesture in hand would sound, as (its id, the pitch it sounds at), for a caller
    /// that plays what is being edited: a note being drawn, with no id yet; a note pressed, at its
    /// own pitch; and, once a drag moves notes, the earliest of them at the pitch the move takes it
    /// to. None while the button holds no note.
    pub fn audition(&self) -> Option<(Option<u64>, i32)> {
        self.audition
    }

    /// The mark beside the keyboard for the row the pointer is on, as (pitch, rect), while it is
    /// on the note grid.
    pub fn hover_key(&self) -> Option<(i32, Rect)> {
        self.last_hover_key
    }

    /// Where each point was drawn this frame, and the remove buttons standing beside them.
    pub fn point_rects(&self) -> &[(u64, Rect)] {
        &self.last_points
    }
    pub fn point_del_rects(&self) -> &[(u64, Rect)] {
        &self.last_point_dels
    }

    /// Each pitch line as it reached the painter; none that was not drawn.
    pub fn point_lines(&self) -> &[Vec<Pos2>] {
        &self.last_point_lines
    }

    /// The command lane's gutter as it was last drawn -- where the caller puts the focused mark's
    /// editor. `Rect::ZERO` before the first frame.
    pub fn gutter_rect(&self) -> Rect {
        self.last_gutter
    }

    /// The command lane's content strip as last drawn (right of the gutter).
    pub fn lane_rect(&self) -> Rect {
        self.last_lane
    }

    /// The lane's rows as last drawn, top to bottom.
    pub fn lane_row_rects(&self) -> &[Rect] {
        &self.last_rows
    }

    /// The lane marks selected, by id.
    pub fn lane_selection(&self) -> &[u64] {
        &self.lane_sel
    }

    /// Select these lane marks instead: the caller's, after an edit that gave them new ids.
    pub fn select_marks(&mut self, ids: Vec<u64>) {
        self.lane_sel = ids;
    }

    /// The pitch lines' points picked, by id.
    pub fn point_selection(&self) -> &[u64] {
        &self.point_sel
    }

    /// Pick these points instead: the caller's, after an edit that gave them new ids.
    pub fn select_points(&mut self, ids: Vec<u64>) {
        self.point_sel = ids;
    }

    /// Where points were last picked by a gesture that picks several -- a band let go, at the
    /// pointer there, or a Shift+click that added one, at that point -- as (a count that moves on
    /// with each, step, row): where a control of the caller's for the pick is to stand.
    pub fn point_pick(&self) -> Option<(u64, f64, f32)> {
        self.point_pick
    }

    /// A step and a row where the grid drew them last.
    pub fn pos_of(&self, step: f64, row: f32) -> Pos2 {
        let g = self.last_grid;
        pos2(g.left() + ((step - self.scroll_beats) as f32) * self.px_per_beat, g.top() + (self.top_pitch - row) * self.row_h + self.row_h * 0.5)
    }

    /// The reference lines as drawn this frame (`PitchPath::reference`).
    pub fn reference_lines(&self) -> &[Vec<Pos2>] {
        &self.last_reference
    }

    /// Where each note's bar was drawn this frame.
    pub fn note_rects(&self) -> &[(u64, Rect)] {
        &self.last_notes
    }

    // The fine gear on a value drag: the point the value is read from, which with shift held moves
    // `FINE_GEAR` of the pointer's motion, as SIDbase's curve plot does, and keeps how far it has
    // fallen behind once shift comes up, so letting go never makes the value jump. `at` is where
    // the value is drawn: held from the press, shift starts there rather than under the pointer.
    // One value drag runs at a time, so all share it.
    fn geared(&mut self, shift: bool, cur: Pos2, at: Pos2) -> Pos2 {
        match self.gear_last {
            None if shift => self.gear_off = at - cur,
            Some(last) if shift => self.gear_off -= (cur - last) * (1.0 - crate::FINE_GEAR),
            _ => {}
        }
        self.gear_last = Some(cur);
        cur + self.gear_off
    }

    /// The [`Around`] notes as drawn this frame, and the part of each span in view, by span id.
    pub fn around_rects(&self) -> &[(u64, Rect)] {
        &self.last_around
    }
    pub fn around_spans(&self) -> &[(u64, Rect)] {
        &self.last_spans_around
    }
    /// The shadow notes as drawn this frame, by index into `Around::shadows`.
    pub fn shadow_rects(&self) -> &[(usize, Rect)] {
        &self.last_shadows
    }

    /// Let go of everything held about the clip being edited, as when the caller opens another in
    /// its place: what is picked, the lane's focus, the cell, a press, and a click waiting to open a
    /// shadow note's. A selection or a focus carried over would act on the other clip, and a press
    /// kept would pair a click there into a double-click here. The roll does this itself when it
    /// asks for another (`PianoEdit::OpenAround`).
    pub fn let_go(&mut self) {
        self.selected.clear();
        self.lane_focus = None;
        self.lane_sel.clear();
        self.point_sel.clear();
        self.last_press = None;
        self.point_drag = None;
        self.point_pending = None;
        self.cell = None;
        self.shadow_click = None;
        self.land_next = None;
    }
    /// The left-edge sockets drawn this frame (`PianoEdit::LinkIn`).
    pub fn in_rects(&self) -> &[(u64, Rect)] {
        &self.last_ins
    }
    pub fn link_rects(&self) -> &[(u64, Rect)] {
        &self.last_links
    }
    /// The grips drawn this frame, as (note, whether it is the start's, rect): on the ends a press
    /// resizes, and only on the note the pointer is on.
    pub fn grip_rects(&self) -> &[(u64, bool, Rect)] {
        &self.last_grips
    }
    pub fn ramp_rects(&self) -> &[(u64, Rect)] {
        &self.last_ramps
    }
    pub fn joined_notes(&self) -> &[u64] {
        &self.last_joins
    }
    pub fn connections(&self) -> &[(u64, Pos2, Pos2, bool)] {
        &self.last_conns
    }
    /// Each note's whole sounding span, which for a bare trigger is wider than its drawn bar.
    pub fn span_rects(&self) -> &[(u64, Rect)] {
        &self.last_spans
    }

    /// The mark the lane's callout stands for and the text it drew, while one is up.
    pub fn callout(&self) -> Option<(u64, &str)> {
        self.last_callout.as_ref().map(|(id, t)| (*id, t.as_str()))
    }

    /// The fanned row over the command lane, while one is open.
    pub fn fan_row(&self) -> Option<crate::fan::FanRow> {
        self.last_fan
    }

    /// Where each command-lane mark was drawn this frame, as its pick column.
    pub fn mark_rects(&self) -> &[(u64, Rect)] {
        &self.last_marks
    }

    /// Where the marks around the clip were drawn this frame: (index into `Around::marks`, block).
    pub fn around_mark_rects(&self) -> &[(usize, Rect)] {
        &self.last_around_marks
    }

    /// The operand rows the marks drew this frame, as `(mark, slot, rect)`. Empty at a zoom too
    /// narrow to draw one, which is the answer to "can this be edited here".
    pub fn field_rects(&self) -> &[(u64, usize, Rect)] {
        &self.last_fields
    }

    /// The remove buttons the marks drew this frame. Empty at a zoom too narrow to hold one.
    pub fn del_rects(&self) -> &[(u64, Rect)] {
        &self.last_dels
    }

    /// The names the marks wrote this frame: the mark, the rect the whole text takes -- past its
    /// block where it is cut -- whether it runs across, and its size in px.
    pub fn name_rects(&self) -> &[(u64, Rect, bool, f32)] {
        &self.last_names
    }

    /// The step the command lane is focused on, and the mark on it if the focus named one.
    pub fn lane_focus(&self) -> Option<(i64, Option<u64>)> {
        self.lane_focus
    }

    /// Focus a step of the command lane (after the caller has added something to it).
    pub fn focus_lane(&mut self, step: i64, mark: Option<u64>) {
        self.lane_focus = Some((step, mark));
    }

    /// The cell of the note grid last clicked, inside the window, drawn outlined: (step, pitch),
    /// where a paste puts its first note. None before a click, and after `clear_cell`.
    pub fn cell(&self) -> Option<(i64, i32)> {
        self.cell
    }

    /// Forget the cell, as when another clip opens: its steps are not this one's.
    pub fn clear_cell(&mut self) {
        self.cell = None;
    }

    /// The note Left or Right, with or without Shift, landed on in the last pass, for a caller that
    /// sounds it. None in a pass they moved nothing.
    pub fn key_landed(&self) -> Option<u64> {
        self.key_landed
    }

    /// The note grid as it was last drawn. `Rect::ZERO` before the first frame.
    pub fn grid_rect(&self) -> Rect {
        self.last_grid
    }

    /// Replace the selection (e.g. to select a freshly-drawn note).
    pub fn select(&mut self, ids: Vec<u64>) {
        self.selected = ids;
    }

    /// Pick note `id` on the next pass as Left and Right pick one: the cell going to it, brought into
    /// view, and reported as landed on (`key_landed`). For a note of notes the next pass is handed,
    /// such as the first of another clip after a `StepOut`.
    pub fn land_on(&mut self, id: u64) {
        self.land_next = Some(id);
    }

    /// Frame [lo, hi] into a panel `view_h` pixels tall: the tightest zoom that still shows every
    /// row of the range, centred on it. A range too narrow to fill the grid lands at the maximum
    /// zoom -- which is what a one-pitch part wants, and percussion is usually one pitch: its notes
    /// centred and as large as the roll can draw them.
    pub fn frame_pitches(&mut self, lo: i32, hi: i32, view_h: f32) {
        // The grid is what is left after the ruler above it and the command-lane strip below.
        // Measured against the whole panel instead, the bottom of the range frames behind that
        // strip -- which centring alone can get away with and a fit cannot.
        self.fit_grid(lo, hi, (view_h - crate::ts(RULER_H) - self.lane_height(view_h)).max(1.0));
    }

    // The lane's height in a panel `panel_h` tall: a row's each, and never less than LANE_H -- a third
    // of that while small; filling the panel, all of it but the ruler.
    fn lane_height(&self, panel_h: f32) -> f32 {
        if self.lane_fill {
            (panel_h - crate::ts(RULER_H)).max(crate::ts(LANE_H))
        } else {
            let full = crate::ts(LANE_H).max(self.lane_rows as f32 * crate::ts(LANE_ROW_H));
            if self.lane_small { full / 3.0 } else { full }
        }
    }

    /// Bring [lo, hi] into a panel `view_h` pixels tall at the zoom the roll has: where any row of the
    /// range is out of view, centred on it as `frame_pitches` centres one; where all is in view, the
    /// view stays.
    pub fn show_pitches(&mut self, lo: i32, hi: i32, view_h: f32) {
        let grid_h = (view_h - crate::ts(RULER_H) - self.lane_height(view_h)).max(1.0);
        let (span, rows) = ((hi - lo + 1).max(1) as f32, grid_h / self.row_h.max(1.0));
        if hi as f32 > self.top_pitch || (lo as f32) < self.top_pitch - rows + 1.0 {
            self.top_pitch = (hi as f32 + (rows - span) / 2.0).min(self.pitch_hi as f32);
        }
    }

    /// `frame_pitches` against the grid as it was last drawn, instead of a panel height the
    /// caller guesses the grid from -- a guess a few pixels tall puts the lowest note behind the
    /// lanes under the grid once the zoom is at its floor. No-op before the first frame.
    pub fn refit_pitches(&mut self, lo: i32, hi: i32) {
        if self.last_grid.height() > 1.0 {
            self.fit_grid(lo, hi, self.last_grid.height());
        }
    }

    fn fit_grid(&mut self, lo: i32, hi: i32, grid_h: f32) {
        let span = (hi - lo + 1).max(1) as f32;
        self.row_h = (grid_h / span).clamp(ROW_H_MIN, ROW_H_MAX);
        let rows = grid_h / self.row_h;
        // `top_pitch` is a row's top edge and a row runs down from it, so the range lo..hi occupies
        // the band from hi's edge down to lo's, and centring it means splitting what is left over.
        // Centring the pitch value instead -- (lo+hi)/2 at the middle -- is half a row high, which
        // a fitted zoom shows by clipping the bottom note in half. Same off-by-half-a-row as
        // `pitch_of` below, which carries its own note about it.
        self.top_pitch = (hi as f32 + (rows - span) / 2.0).min(self.pitch_hi as f32);
    }

    // The least scroll that puts the steps `from..to` and the row `row` inside `grid`, a step and a
    // row clear of its edges where it has the room, the span's start first where all of it will not
    // fit -- where it is not inside already: a view that shows it, a fitted one say, stays. Whether
    // the view moved.
    fn reveal(&mut self, from: f64, to: f64, row: i32, grid: Rect) -> bool {
        let before = (self.scroll_beats, self.top_pitch);
        let wide = (grid.width() / self.px_per_beat) as f64;
        let pad = if wide > 4.0 { 1.0 } else { 0.0 };
        if from < self.scroll_beats || to > self.scroll_beats + wide {
            if to + pad > self.scroll_beats + wide {
                self.scroll_beats = to + pad - wide;
            }
            if from - pad < self.scroll_beats {
                self.scroll_beats = from - pad;
            }
        }
        // a row runs down from its `top_pitch` edge, so row r is whole on screen for
        // r <= top_pitch <= r - 1 + rows
        let (rows, r) = (grid.height() / self.row_h, row as f32);
        let rpad = if rows > 4.0 { 1.0 } else { 0.0 };
        if r > self.top_pitch || self.top_pitch > r - 1.0 + rows {
            if r + rpad > self.top_pitch {
                self.top_pitch = r + rpad;
            }
            if self.top_pitch > r - rpad - 1.0 + rows {
                self.top_pitch = r - rpad - 1.0 + rows;
            }
        }
        before != (self.scroll_beats, self.top_pitch)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        notes: &[PianoNote],
        total_beats: f64,
        playhead: Option<f64>,
        start_beat: f64,
        marks: &[LaneMark], // everything sitting on the clip's steps, in step order
        offs: &[i64],       // the steps holding a note-off
        ons: &[i64],        // the steps holding a gate on
        path: &PitchPath,
        around: &Around,
    ) -> Vec<PianoEdit> {
        let mut edits = Vec::new();
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let p = ui.painter_at(rect);
        // A command-lane strip sits at the bottom; the note grid fills between the ruler and it. A roll
        // too short for both gives up the grid first and then shares what is left among the strip's
        // rows: they paint clipped to the strip, not to the roll, so a strip standing higher than the
        // roll would draw over whatever stands above it.
        let lane_top = (rect.bottom() - self.lane_height(rect.height())).max(rect.top() + crate::ts(RULER_H));
        let lane_rect = Rect::from_min_max(pos2(rect.left(), lane_top), rect.max);
        let grid = Rect::from_min_max(pos2(rect.left() + self.gutter_w, rect.top() + crate::ts(RULER_H)), pos2(rect.right(), lane_rect.top()));
        self.last_grid = grid;

        // --- zoom / pan (mirrors the timeline: egui delivers ctrl+wheel as zoom_delta) ---
        if let Some(hp) = resp.hover_pos() {
            if rect.contains(hp) {
                let (scroll, zoom, shift) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.shift));
                if zoom != 1.0 {
                    if shift {
                        let anchor = self.top_pitch - (hp.y - grid.top()) / self.row_h;
                        self.row_h = (self.row_h * zoom).clamp(ROW_H_MIN, ROW_H_MAX);
                        self.top_pitch = anchor + (hp.y - grid.top()) / self.row_h;
                    } else {
                        let anchor = self.scroll_beats + (hp.x - grid.left()) as f64 / self.px_per_beat as f64;
                        self.px_per_beat = (self.px_per_beat * zoom).clamp(3.0, 240.0);
                        self.scroll_beats = anchor - (hp.x - grid.left()) as f64 / self.px_per_beat as f64;
                    }
                } else if shift && scroll.y != 0.0 {
                    self.scroll_beats -= scroll.y as f64 / self.px_per_beat as f64;
                } else if scroll.x != 0.0 {
                    self.scroll_beats -= scroll.x as f64 / self.px_per_beat as f64;
                } else if scroll.y != 0.0 {
                    self.top_pitch += scroll.y / self.row_h;
                }
            }
        }
        // Middle-mouse drag pans both axes (latched on press over the grid, like the timeline).
        let mmb = ui.input(|i| i.pointer.middle_down());
        if mmb && (self.panning || resp.hover_pos().is_some_and(|h| rect.contains(h))) {
            self.panning = true;
            let d = ui.input(|i| i.pointer.delta());
            self.scroll_beats -= d.x as f64 / self.px_per_beat as f64;
            self.top_pitch += d.y / self.row_h;
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if !mmb {
            self.panning = false;
        }
        // Back as far as the song's start, which `start_beat` is the clip's distance from: what
        // plays before the clip is drawn there (`Around`), and the clip's first step pinned to the
        // left edge would cut it off.
        self.scroll_beats = self.scroll_beats.max(-start_beat);
        let rows_vis = grid.height() / self.row_h;
        // Scrolled to the bottom, `pitch_lo`'s row is the last whole one: a row runs down from its
        // `top_pitch` edge, so the bottom stop is a row lower than `pitch_lo + rows_vis`, which
        // would leave the lowest note on the keyboard below the grid and out of reach.
        let min_top = (self.pitch_lo as f32 - 1.0 + rows_vis).min(self.pitch_hi as f32);
        self.top_pitch = self.top_pitch.clamp(min_top, self.pitch_hi as f32);

        let (ppb, sb, rh, tp) = (self.px_per_beat, self.scroll_beats, self.row_h, self.top_pitch);
        let x_of = |beat: f64| grid.left() + ((beat - sb) as f32) * ppb;
        let y_top = |pitch: f32| grid.top() + (tp - pitch) * rh;
        let beat_of = |x: f32| sb + (x - grid.left()) as f64 / ppb as f64;
        // The grid a gesture lands on (`snap`), counted from the song's start as its lines are: the
        // nearest line for what is moved or resized, the cell under the pointer for what is put down.
        let quantum = if self.snap { crate::clip_lane::grid_beats(ppb, self.group, self.beats_per_bar) } else { 1.0 };
        let on_grid = |s: f64| ((start_beat + s) / quantum).round() * quantum - start_beat;
        let cell_of = |s: f64| ((start_beat + s) / quantum).floor() * quantum - start_beat;
        // Inverse of y_top: pitch p's row runs down from y_top(p), so the pitch under y is the
        // ceiling. floor() would name the row below and draw every note one semitone under the click.
        let pitch_of = |y: f32| (tp - (y - grid.top()) / rh).ceil() as i32;
        let hits = self.hits;
        // The row a note is drawn on: a hit's own while the roll shows hits.
        let row_of = |nb: &PianoNote| if hits { nb.hit.unwrap_or(nb.pitch) } else { nb.pitch };
        // A hit's diamond, centred on where it sounds.
        let hit_rect = |nb: &PianoNote| {
            let d = (rh - 1.0).clamp(HIT_MIN, HIT_MAX);
            Rect::from_center_size(pos2(x_of(nb.start + nb.late), y_top(row_of(nb) as f32) + rh * 0.5), vec2(d, d))
        };
        // Content clip: right of the gutter, so scrolled-off notes/grid never paint over the keys.
        let pc = ui.painter_at(Rect::from_min_max(pos2(grid.left(), rect.top()), rect.max));

        // How far a note is the note under the pointer: an open one's tail is not, so a note can be
        // drawn on it, and its end is set from the head's edge.
        let body = |nb: &PianoNote| if nb.open { nb.len.min(1.0) } else { nb.len };
        // A note narrower than two grips has none at its start: the right edge wins on narrow notes,
        // so they stay resizable.
        let start_grip = |nb: &PianoNote| x_of(nb.start + body(nb)) - x_of(nb.start + nb.late) > 2.0 * GRIP_W;
        // Note (and edge) under a point.
        let hit = |pos: Pos2| -> Option<(u64, Edge)> {
            // A hit is a point in time: all of it is the body, with no ends to take hold of.
            if hits {
                return notes.iter().rev().find(|n| n.hit.is_some() && hit_rect(n).expand(2.0).contains(pos)).map(|n| (n.id, Edge::Body));
            }
            for nb in notes.iter().rev() {
                let yt = y_top(nb.pitch as f32);
                if pos.y < yt || pos.y > yt + rh {
                    continue;
                }
                let (x0, x1) = (x_of(nb.start + nb.late), x_of(nb.start + body(nb)));
                if pos.x < x0 - 3.0 || pos.x > x1 + 3.0 {
                    continue;
                }
                let edge = if (x1 - pos.x).abs() <= GRIP_W {
                    Edge::Right
                } else if (pos.x - x0).abs() <= GRIP_W && start_grip(nb) {
                    Edge::Left
                } else {
                    Edge::Body
                };
                return Some((nb.id, edge));
            }
            None
        };
        let note_of = |id: u64| notes.iter().find(|n| n.id == id);
        let col = (x_of(1.0) - x_of(0.0)).max(1.0);
        // The tie/glide socket: vertically centred at the note's right end, where a connection to
        // what comes next starts -- a grip's width in from it, where a note's end is the grip.
        let link_rect = |nb: &PianoNote| -> Rect {
            let w = (col * 0.25).clamp(SOCKET_MIN, SOCKET_MAX).min(rh.max(6.0));
            Rect::from_center_size(pos2(x_of(nb.start + nb.len) - GRIP_W - w * 0.5, y_top(nb.pitch as f32) + rh * 0.5), vec2(w, w))
        };
        // Is the pointer on this note: on its row, anywhere from its start to just past its end.
        let on_note = |nb: &PianoNote, pos: Pos2| -> bool {
            let yt = y_top(nb.pitch as f32);
            Rect::from_min_max(pos2(x_of(nb.start), yt), pos2(x_of(nb.start + nb.len) + 2.0, yt + rh)).contains(pos)
        };
        // Not while the pitch lines are edited: the socket stands where a note's line ends. Nor while
        // the roll shows hits, which neither shows the lines nor connects.
        let edit = self.path_edit && !hits;
        // A grip wins where a socket's reach meets it, so the cursor's resize arrows and the press
        // say the same thing.
        let on_grip = |pos: Pos2| matches!(hit(pos), Some((_, Edge::Left | Edge::Right)));
        let link_at = |pos: Pos2| -> Option<u64> {
            if on_grip(pos) {
                return None;
            }
            notes.iter().rev().find(|n| !edit && !hits && link_rect(n).expand(2.0).contains(pos)).map(|n| n.id)
        };
        // The same socket at the left end of a note with nothing before it on screen, a grip's width
        // in: what it continues is before the view, so the connection is made from the note it
        // arrives at. Not while the pitch lines are edited either, since a line starts there.
        let in_rect = |nb: &PianoNote| -> Rect {
            let r = link_rect(nb);
            r.translate(vec2(x_of(nb.start) + GRIP_W - r.left(), 0.0))
        };
        let in_at = |pos: Pos2| -> Option<u64> {
            if on_grip(pos) {
                return None;
            }
            notes.iter().rev().find(|n| !edit && !hits && n.from.is_none() && in_rect(n).expand(2.0).contains(pos)).map(|n| n.id)
        };
        // Where a connection from `from` may land: the note that follows it, and only that one --
        // a connection says what happens at the second note against what sounded immediately
        // before, so there is exactly one note it can be about. The pointer counts as on that note
        // anywhere in its reach, from its step to just past its end: aiming at the note's edge is
        // the instinct, and that is not always inside the drawn bar.
        let link_target = |from: u64, pos: Pos2| -> Option<u64> {
            let src = notes.iter().find(|n| n.id == from)?;
            let next = notes.iter().filter(|n| n.start > src.start).min_by(|a, b| a.start.total_cmp(&b.start))?;
            (on_note(next, pos) || hit(pos).is_some_and(|(id, _)| id == next.id)).then_some(next.id)
        };

        // --- interaction ---
        // Shift is the fine gear's; what picks, draws a note per step and frees a point's pitch is
        // the caller's to choose (`mods`).
        let held = ui.input(|i| i.modifiers);
        let (shift, pick, scribble, free) = (held.shift, self.mods.pick.held(held), self.mods.scribble.held(held), self.mods.free.held(held));
        // Keyboard editing is live whenever the roll is open (in SIDbase it only exists in the DAW
        // view, where the arrows/Delete are otherwise unbound) as long as no text field is capturing
        // keys -- so a selection survives clicking the ruler to seek, etc.
        let typing = ui.memory(|m| m.focused().is_some());
        let acts = self.key_acts.take();
        self.key_landed = None;
        // Only hits are picked while the roll shows them: whatever else was picked before it did,
        // and every point no hit picked carries, is let go of.
        if hits {
            self.selected.retain(|id| notes.iter().any(|n| n.id == *id && n.hit.is_some()));
            let sel = &self.selected;
            self.point_sel.retain(|p| path.points.iter().any(|lp| lp.id == *p && lp.owner.is_some_and(|o| sel.contains(&o))));
        }
        if let Some(n) = self.land_next.take().and_then(|id| notes.iter().find(|n| n.id == id && (!hits || n.hit.is_some()))) {
            self.selected = vec![n.id];
            let sel = &self.selected;
            self.point_sel = path.points.iter().filter(|p| !p.derived && p.owner.is_some_and(|o| sel.contains(&o))).map(|p| p.id).collect();
            self.cell = Some((n.start.max(0.0) as i64, row_of(n)));
            self.key_range = Some((n.id, n.id, self.selected.clone()));
            self.key_landed = Some(n.id);
            let len = if n.open { 1.0 } else { n.len.max(1.0) };
            if self.reveal(n.start, n.start + n.late + len, row_of(n), grid) {
                ui.ctx().request_repaint();
            }
        }
        if self.keys && !typing {
            let (ka, cut, copy, paste) = ui.input(|i| {
                let sem = |want: fn(&egui::Event) -> bool| i.events.iter().any(want);
                (
                    acts.unwrap_or_else(|| PianoKeys::as_they_ship(i)),
                    sem(|e| matches!(e, egui::Event::Cut)),
                    sem(|e| matches!(e, egui::Event::Copy)),
                    sem(|e| matches!(e, egui::Event::Paste(_))),
                )
            });
            // Every note a band could take -- the hits alone while they show -- and the points they
            // carry, as a band over the whole roll would.
            if ka.select_all {
                self.selected = notes.iter().filter(|n| !hits || n.hit.is_some()).map(|n| n.id).collect();
                let sel = &self.selected;
                self.point_sel = path.points.iter().filter(|p| !p.derived && p.owner.is_some_and(|o| sel.contains(&o))).map(|p| p.id).collect();
            }
            // Left and Right pick the note before the first picked or after the last, or with none
            // picked, before or after the cell last clicked. With Shift they move the far end of the
            // run picked, as a tracker's block grows and shrinks: the run the keys last picked, while
            // it is still what is picked, and otherwise one from the picked notes' far end. Each
            // picks as a click would, the cell going to the note landed on, and brings it into view.
            if ka.prev || ka.next || ka.sel_prev || ka.sel_next {
                let mut order: Vec<&PianoNote> = notes.iter().filter(|n| !hits || n.hit.is_some()).collect();
                order.sort_by(|a, b| a.start.total_cmp(&b.start).then(row_of(a).cmp(&row_of(b))));
                let at: Vec<usize> = (0..order.len()).filter(|&k| self.selected.contains(&order[k].id)).collect();
                let next = ka.next || ka.sel_next;
                let pos = |id: u64| order.iter().position(|n| n.id == id);
                // as (where it grew from, its far end)
                let run = match &self.key_range {
                    Some((from, end, made)) if *made == self.selected => pos(*from).zip(pos(*end)),
                    _ => None,
                }
                .or_else(|| Some(if next { (*at.first()?, *at.last()?) } else { (*at.last()?, *at.first()?) }));
                // (the note landed on, where the run it ends grew from)
                let land = match run.filter(|_| ka.sel_prev || ka.sel_next) {
                    Some((from, end)) => (if next { Some(end + 1) } else { end.checked_sub(1) }).map(|k| (k, from)),
                    None => match (at.first(), at.last(), self.cell) {
                        (Some(_), Some(&last), _) if next => Some(last + 1),
                        (Some(&first), Some(_), _) => first.checked_sub(1),
                        (None, _, Some((step, _))) if self.selected.is_empty() => if next {
                            order.iter().position(|n| n.start >= step as f64)
                        } else {
                            order.iter().rposition(|n| n.start < step as f64)
                        },
                        _ => None,
                    }
                    .map(|k| (k, k)),
                };
                // past the last note, or before the first, with one picked or the cell set
                if (ka.prev || ka.next) && land.is_none_or(|l| l.0 >= order.len()) && (!self.selected.is_empty() || self.cell.is_some()) {
                    edits.push(PianoEdit::StepOut { next });
                }
                if let Some((k, from)) = land.filter(|l| l.0 < order.len()) {
                    let n = order[k];
                    self.selected = order[k.min(from)..=k.max(from)].iter().map(|n| n.id).collect();
                    let sel = &self.selected;
                    self.point_sel = path.points.iter().filter(|p| !p.derived && p.owner.is_some_and(|o| sel.contains(&o))).map(|p| p.id).collect();
                    self.cell = Some((n.start.max(0.0) as i64, row_of(n)));
                    self.key_range = Some((order[from].id, n.id, self.selected.clone()));
                    self.key_landed = Some(n.id);
                    // an open note's head: its tail is grid
                    let len = if n.open { 1.0 } else { n.len.max(1.0) };
                    if self.reveal(n.start, n.start + n.late + len, row_of(n), grid) {
                        ui.ctx().request_repaint();
                    }
                }
            }
            // Alt+Shift+Left and Right: the picked notes a step earlier or later, with their points,
            // where every one of them stays in the clip. Ids are steps, as a drag's move reads them,
            // so the selection, the cell and the run Shift picked go along.
            for (on, d) in [(ka.earlier, -1i64), (ka.later, 1)] {
                let inside = |id: &u64| (0..total_beats as i64).contains(&(*id as i64 + d));
                if !on || self.selected.is_empty() || !self.selected.iter().all(inside) {
                    continue;
                }
                edits.push(PianoEdit::Move { ids: self.selected.clone(), dpitch: 0, dstart: d, points: self.point_sel.clone(), copy: false });
                let lead = if d < 0 { self.selected.iter().min() } else { self.selected.iter().max() };
                let lead = lead.and_then(|&id| notes.iter().find(|n| n.id == id));
                let run = self.key_range.as_ref().is_some_and(|r| r.2 == self.selected);
                if let Some(c) = self.cell.as_mut().filter(|c| self.selected.contains(&(c.0 as u64))) {
                    c.0 += d;
                }
                for id in self.selected.iter_mut().chain(self.point_sel.iter_mut()) {
                    *id = (*id as i64 + d).max(0) as u64;
                }
                match self.key_range.as_mut() {
                    Some(r) if run => *r = ((r.0 as i64 + d) as u64, (r.1 as i64 + d) as u64, self.selected.clone()),
                    _ => {}
                }
                if let Some(n) = lead {
                    let len = if n.open { 1.0 } else { n.len.max(1.0) };
                    if self.reveal(n.start + d as f64, n.start + d as f64 + n.late + len, row_of(n), grid) {
                        ui.ctx().request_repaint();
                    }
                }
            }
            // The arrows and Delete take the picked points with the notes, or alone.
            if !self.selected.is_empty() || !self.point_sel.is_empty() {
                // not the pitch of a hit, which its diamond does not show
                for (on, step) in [(ka.up, 1), (ka.down, -1), (ka.oct_up, 12), (ka.oct_down, -12)] {
                    if on && !hits {
                        edits.push(PianoEdit::Move { ids: self.selected.clone(), dpitch: step, dstart: 0, points: self.point_sel.clone(), copy: false });
                    }
                }
                // Notes deleted leave their bend points standing; points picked on their own go.
                if ka.delete {
                    let points = if self.selected.is_empty() { self.point_sel.clone() } else { Vec::new() };
                    edits.push(PianoEdit::Delete { ids: self.selected.clone(), points });
                    self.selected.clear();
                    self.point_sel.clear();
                }
            }
            if !self.selected.is_empty() {
                if copy || cut {
                    edits.push(PianoEdit::Copy { ids: self.selected.clone() });
                }
                // Shift+T / Shift+G as they ship: connect the whole selection to what comes before
                // each note, the fast path for what the right-edge socket does one at a time.
                for (on, kind) in [(ka.tie, 'T'), (ka.glide, 'G')] {
                    if on && !hits {
                        edits.push(PianoEdit::LinkKeys { ids: self.selected.clone(), kind });
                    }
                }
                if ka.quantize {
                    edits.push(PianoEdit::Quantize { ids: self.selected.clone() });
                }
                if cut {
                    edits.push(PianoEdit::Delete { ids: self.selected.clone(), points: Vec::new() });
                    self.selected.clear();
                    self.point_sel.clear();
                }
            }
            if paste {
                edits.push(PianoEdit::Paste);
            }
        }
        // Press regions: note interactions fire only for presses in the note grid; the ruler scrubs;
        // the bottom lane content edits command values.
        let ruler = Rect::from_min_max(pos2(grid.left(), rect.top()), pos2(rect.right(), grid.top()));
        let lc = Rect::from_min_max(pos2(grid.left(), lane_rect.top()), lane_rect.max); // lane content (bars)
        // A press is the roll's only where nothing stands over it there: a list floating over the
        // lane or the grid -- a gutter picker's -- takes its own presses, and the raw pointer state
        // read below must not grab, focus or draw under it.
        let press = ui.input(|i| i.pointer.press_origin())
            .filter(|&o| ui.ctx().layer_id_at(o).is_none_or(|l| l == ui.layer_id() || l.order < ui.layer_id().order));
        let press_in_ruler = press.is_some_and(|o| ruler.contains(o));
        let press_in_lane = press.is_some_and(|o| lc.contains(o));
        let primary_down = ui.input(|i| i.pointer.primary_down());
        if !primary_down {
            self.gear_last = None;
            self.gear_off = egui::Vec2::ZERO;
        }
        // The pitch lines and their points. One mapping, read by the drag and by the paint, for the
        // same reason the command lane keeps one: a whole pitch is its row's middle, which is where
        // a note's bar is struck through.
        let y_mid = |v: f32| grid.top() + (tp - v) * rh + rh * 0.5;
        let v_at = |y: f32| tp + 0.5 - (y - grid.top()) / rh;
        let snap = |v: f32| if free { v } else { v.round() };
        // A flat line says nothing its note's bar does not, so only a line that moves is drawn
        // while the lines are not being edited, as in Bitwig.
        let shown: Vec<&Vec<(f64, f32)>> = path.lines.iter().filter(|l| !hits && (edit || l.iter().any(|v| v.1 != l[0].1))).collect();
        let pt_rect = |lp: &PointDot| Rect::from_center_size(pos2(x_of(lp.step as f64), y_mid(lp.value)), vec2(2.0 * POINT_R, 2.0 * POINT_R));
        // Beside the point, up and to the right, or down where the grid's top would cut it off.
        let pdel_rect = |lp: &PointDot| {
            let (r, w) = (pt_rect(lp), crate::ts(MARK_DEL_W));
            let y = if r.top() - w - 1.0 < grid.top() { r.bottom() + 1.0 } else { r.top() - w - 1.0 };
            Rect::from_min_size(pos2(r.right() + 2.0, y), vec2(w, w))
        };
        let point_at = |q: Pos2| path.points.iter().rev().find(|lp| edit && grid.contains(q) && pt_rect(lp).expand(3.0).contains(q));
        let pdel_at = |q: Pos2| path.points.iter().find(|lp| edit && !lp.derived && pdel_rect(lp).contains(q));
        // The line a point lands on, as the step it names and the line's own value on that step.
        let path_at = |q: Pos2| -> Option<(i64, f32)> {
            if !edit || !grid.contains(q) {
                return None;
            }
            shown.iter().find_map(|l| {
                let (a, b) = (l.first()?.0.ceil(), l.last()?.0.floor());
                let near = l.windows(2).any(|w| {
                    seg_dist(q, pos2(x_of(w[0].0), y_mid(w[0].1)), pos2(x_of(w[1].0), y_mid(w[1].1))) <= PATH_REACH
                });
                if !near || a > b {
                    return None;
                }
                let s = on_grid(beat_of(q.x)).clamp(a, b);
                Some((s as i64, line_at(l, s)?))
            })
        };
        // Whatever on the lines is at a point has it before the notes do.
        let taken = |q: Pos2| point_at(q).is_some() || pdel_at(q).is_some() || path_at(q).is_some();
        let press_in_grid = press.is_some_and(|o| grid.contains(o) && !taken(o));
        // --- a point drags both ways: it is a corner of a line, placed in time and in pitch. A
        //     press on a line where none stands puts one there and holds it, so adding a point
        //     and shaping the line with it are one gesture. ---
        if ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary)) {
            if let Some(o) = press.filter(|o| pdel_at(*o).is_none()) {
                match (point_at(o), path_at(o)) {
                    // One of several picked: a drag of it takes them all.
                    (Some(lp), _) if !lp.derived && self.point_sel.len() > 1 && self.point_sel.contains(&lp.id) => {
                        self.point_group = Some((self.point_sel.clone(), o, lp.step, (0, 0.0)));
                    }
                    (Some(lp), _) => {
                        self.point_drag = Some((lp.id, false));
                        // a point dragged on its own is the pick no longer, and a click picks it
                        // (below); Shift leaves the pick to the click, which adds to it
                        if !pick {
                            self.point_sel.clear();
                        }
                    }
                    // One command to a step, so not onto a step that already has a point, even
                    // where it stands on another line.
                    (None, Some((step, value))) if path.points.iter().all(|p| p.step != step) => {
                        edits.push(PianoEdit::AddPoint { step, value });
                        self.point_pending = Some(step);
                    }
                    _ => {}
                }
            }
        }
        if !primary_down {
            self.point_drag = None;
            self.point_pending = None;
            self.point_group = None;
        } else if let (None, Some(s)) = (self.point_drag, self.point_pending) {
            if let Some(lp) = path.points.iter().find(|p| !p.derived && p.step == s) {
                self.point_drag = Some((lp.id, false));
                self.point_pending = None;
            }
        }
        if let Some((id, moved)) = self.point_drag {
            if let (Some(cur), Some(lp)) = (resp.interact_pointer_pos().or_else(|| resp.hover_pos()), path.points.iter().find(|p| p.id == id)) {
                // Only once the pointer has moved: a point on a slope is not on a whole pitch, and
                // a press that snapped it there would bend a line nobody dragged.
                let far = ui.ctx().options(|o| o.input_options.max_click_dist);
                let moved = moved || press.is_some_and(|o| o.distance(cur) > far);
                self.point_drag = Some((id, moved));
                let (step, value) = (on_grid(beat_of(cur.x)).max(0.0) as i64, snap(v_at(cur.y)));
                if moved && (step != lp.step || value != lp.value) {
                    edits.push(PianoEdit::MovePoint { id, step, value });
                }
            }
        }
        // The points picked, in hand: each as far, and as many rows, as the pointer has gone, the
        // one pressed landing on the grid.
        if let Some((ids, o, s0, sent)) = self.point_group.clone() {
            if let Some(cur) = resp.interact_pointer_pos().or_else(|| resp.hover_pos()) {
                let far = ui.ctx().options(|opt| opt.input_options.max_click_dist);
                if o.distance(cur) > far || sent != (0, 0.0) {
                    let dstep = on_grid(s0 as f64 + ((cur.x - o.x) / ppb) as f64) as i64 - s0;
                    let dv = v_at(cur.y) - v_at(o.y);
                    let dvalue = if free { dv } else { dv.round() };
                    if (dstep, dvalue) != sent {
                        edits.push(PianoEdit::MovePoints { ids: ids.clone(), dstep, dvalue });
                        self.point_group = Some((ids, o, s0, (dstep, dvalue)));
                    }
                }
            }
        }
        if self.point_drag.is_some() || self.point_group.is_some() || resp.hover_pos().is_some_and(|q| point_at(q).is_some()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        } else if resp.hover_pos().is_some_and(|q| path_at(q).is_some()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        // --- the loop's points: the ruler is split as the timeline's is, its upper half the loop's --
        //     a point drags, the band between them moves all three -- and its lower half the
        //     playhead's. A press on the loop never scrubs. ---
        let loop_half = |q: Pos2| ruler.contains(q) && q.y < ruler.center().y;
        let loop_xs = self.loop_marks.map(|(a, r, b, _)| (x_of(a - start_beat), x_of(r - start_beat), x_of(b - start_beat)));
        let on_band = |q: Pos2| loop_half(q) && loop_xs.is_some_and(|xs| LoopGrab::in_band(q.x, xs));
        let on_point = |q: Pos2| loop_half(q) && loop_xs.is_some_and(|xs| LoopGrab::near(q.x, xs));
        // a loop point is a tick: on the grid as drawn while `snap` is on, and on a step while it is off
        let loop_snap = |t: f64| (t / quantum).round() * quantum;
        if !primary_down || !resp.is_pointer_button_down_on() {
            self.loop_drag = None;
        } else if ui.input(|i| i.pointer.primary_pressed()) {
            if let (Some(o), Some(xs), Some((ls, ..))) = (press.filter(|&o| loop_half(o)), loop_xs, self.loop_marks) {
                self.loop_drag = LoopGrab::at(o.x, xs, start_beat + beat_of(o.x) - ls).map(|g| LoopHold::new(g, o));
            }
        }
        if let (Some(mut hold), Some((ls, lr, le, _))) = (self.loop_drag, self.loop_marks) {
            // only as they move: a press that moves none is a click, which seeks (below)
            if let Some(cur) = resp.interact_pointer_pos().or_else(|| resp.hover_pos()) {
                let click_dist = ui.ctx().options(|o| o.input_options.max_click_dist);
                if let Some((a, r, b)) = hold.drag_to(cur, click_dist, (ls, lr, le), start_beat + beat_of(cur.x), loop_snap) {
                    edits.push(PianoEdit::SetLoop { start: a, repeat: r, end: b });
                }
            }
            self.loop_drag = Some(hold);
            ui.ctx().set_cursor_icon(if matches!(hold.grab, LoopGrab::Band(_)) { egui::CursorIcon::Grabbing } else { egui::CursorIcon::ResizeHorizontal });
        } else if let Some(q) = resp.hover_pos() {
            // the pointer says what the loop's half does, which nothing drawn there does
            if on_point(q) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            } else if on_band(q) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        // --- ruler scrub ---
        if primary_down && press_in_ruler && self.loop_drag.is_none() {
            self.scrubbing = true;
        } else if !primary_down {
            self.scrubbing = false;
        }
        // On the grid as drawn while `snap` is on, as the timeline's ruler puts the playhead down;
        // off, where the pointer is.
        let snap = self.snap;
        let seek_at = |x: f32| (start_beat + if snap { on_grid(beat_of(x)) } else { beat_of(x) }).max(0.0);
        if self.scrubbing {
            if let Some(cur) = resp.interact_pointer_pos().or_else(|| resp.hover_pos()) {
                // Anywhere from the song's start, as the timeline's own ruler: the roll shows what
                // plays around the clip too, and the ruler over it seeks there.
                edits.push(PianoEdit::Seek { tick: seek_at(cur.x) });
            }
        }
        // A double click on the loop's band switches it on or off, and anywhere else on the ruler but
        // a loop point plays from there; a click on the band seeks, as its press took hold of the band.
        if resp.double_clicked() {
            if let Some(p) = resp.interact_pointer_pos().filter(|p| ruler.contains(*p)) {
                if on_band(p) {
                    edits.push(PianoEdit::ToggleLoop);
                } else if !on_point(p) {
                    edits.push(PianoEdit::PlayFrom { tick: seek_at(p.x) });
                }
            }
        } else if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos().filter(|&p| on_band(p) && !on_point(p)) {
                edits.push(PianoEdit::Seek { tick: seek_at(p.x) });
            }
        }
        if resp.secondary_clicked() {
            if let Some(p) = resp.interact_pointer_pos().filter(|p| ruler.contains(*p)) {
                edits.push(PianoEdit::RulerMenu { at: loop_snap(start_beat + beat_of(p.x)).max(0.0) });
            }
        }
        // A press on the keyboard holds a key; the hold follows the pointer over the keys, the black
        // ones first since they are drawn over the whites, and lets go with the button.
        if ui.input(|i| i.pointer.primary_pressed()) {
            self.key_held = press.is_some_and(|o| o.x < grid.left() && o.y >= grid.top() && o.y < grid.bottom());
        }
        if !primary_down {
            self.key_held = false;
        }
        self.pressed_key = if self.key_held {
            resp.interact_pointer_pos().or_else(|| resp.hover_pos()).and_then(|q| {
                let on = |black: bool| self.last_keys.iter().find(|(p, r)| is_black(*p, self.key_origin) == black && r.contains(q)).map(|k| k.0);
                on(true).or_else(|| on(false))
            })
        } else {
            None
        };
        // A double-click on a key picks every note on its row, and the points they carry. Where the
        // pointer is, not `press`: the double-click is reported on the release, when there is none.
        if resp.double_clicked() {
            let key = resp.interact_pointer_pos().filter(|q| q.x < grid.left() && q.y >= grid.top() && q.y < grid.bottom()).and_then(|q| {
                let on = |black: bool| self.last_keys.iter().find(|(p, r)| is_black(*p, self.key_origin) == black && r.contains(q)).map(|k| k.0);
                on(true).or_else(|| on(false))
            });
            if let Some(key) = key {
                self.selected = notes.iter().filter(|n| (!hits || n.hit.is_some()) && row_of(n) == key).map(|n| n.id).collect();
                let sel = &self.selected;
                self.point_sel = path.points.iter().filter(|p| !p.derived && p.owner.is_some_and(|o| sel.contains(&o))).map(|p| p.id).collect();
            }
        }
        // Where each mark sits. Marks sharing a step of a row split that step's column between them.
        let mark_x = |k: usize| -> (f32, f32) {
            let (step, row) = (marks[k].step, marks[k].row);
            let n = marks.iter().filter(|m| m.step == step && m.row == row).count().max(1);
            let i = marks[..k].iter().filter(|m| m.step == step && m.row == row).count();
            let (x0, x1) = (x_of(step as f64), x_of(step as f64 + 1.0));
            let w = ((x1 - x0) / n as f32).max(2.0);
            (x0 + w * (i as f32 + 0.5), w)
        };
        // The lane's rows, top to bottom, sharing its height, and each one's value axis: 0 sits on
        // its floor line and the maximum at the top of the block a mark fills. One set, read by the
        // drag and by the paint -- derived twice, a bar is drawn at a height the drag that made it
        // would not produce.
        let n_rows = self.lane_rows.max(1);
        let row_h = lc.height() / n_rows as f32;
        let row_rect = |r: usize| Rect::from_min_max(pos2(lc.left(), lc.top() + r as f32 * row_h), pos2(lc.right(), lc.top() + (r + 1) as f32 * row_h));
        let row_at = |y: f32| (((y - lc.top()) / row_h).floor().max(0.0) as usize).min(n_rows - 1);
        let floor_y = |r: usize| row_rect(r).bottom() - 3.0;
        let content_h = (row_h - 6.0).max(1.0);
        let chip_top = |r: usize| floor_y(r) - content_h;
        // A mark's operand rows, under its tag. `None` where the column is too narrow to read one
        // or the rows would not fit above the floor -- at that zoom the mark is a marker and the
        // gutter is the only way in, which is what "with enough zoom" means here.
        let field_rect = |k: usize, i: usize| -> Option<Rect> {
            let (mx, w) = mark_x(k);
            let (n, r) = (marks[k].fields.len(), marks[k].row);
            if i >= n || w < crate::ts(FIELD_MIN_W) || chip_top(r) + crate::ts(MARK_TAG_H) + crate::ts(FIELD_H) * n as f32 > floor_y(r) {
                return None;
            }
            let top = chip_top(r) + crate::ts(MARK_TAG_H) + crate::ts(FIELD_H) * i as f32;
            Some(Rect::from_min_max(pos2(mx - w * 0.5 + 2.0, top), pos2(mx + w * 0.5 - 2.0, top + crate::ts(FIELD_H) - 1.0)))
        };
        // A mark's remove button, at the top-right of its block, beside the tag.
        let del_rect = |k: usize| -> Option<Rect> {
            let (mx, w) = mark_x(k);
            (w >= crate::ts(MARK_DEL_MIN_W)).then(|| {
                let half = (w * 0.5 - 1.0).max(1.0);
                Rect::from_min_size(pos2(mx + half - crate::ts(MARK_DEL_W) - 1.0, chip_top(marks[k].row) + 1.0), vec2(crate::ts(MARK_DEL_W), crate::ts(MARK_DEL_W)))
            })
        };
        // What a mark answers to: its slot of the column, the height of its row, and never narrower
        // than 6px either side of its middle, where a 2px column is still meant to be hit.
        let mark_rect = |k: usize| -> Rect {
            let (mx, w) = mark_x(k);
            let rr = row_rect(marks[k].row);
            Rect::from_min_max(pos2(mx - (w * 0.5).max(6.0), rr.top()), pos2(mx + (w * 0.5).max(6.0), rr.bottom()))
        };
        let del_at = |pt: Pos2| -> Option<usize> {
            (0..marks.len()).find(|&k| del_rect(k).is_some_and(|r| r.contains(pt)))
        };
        // Which operand row a point is on, as (mark, slot).
        let field_at = |pt: Pos2| -> Option<(usize, usize)> {
            (0..marks.len()).find_map(|k| {
                (0..marks[k].fields.len())
                    .find(|&i| field_rect(k, i).is_some_and(|r| r.contains(pt)))
                    .map(|i| (k, i))
            })
        };
        // The mark nearest a point in the row it is over, within half a slot of it (or 6px,
        // whichever is more forgiving: a mark in a 2px column is still meant to be hit).
        let mark_at = |pt: Pos2| -> Option<usize> {
            let row = row_at(pt.y);
            (0..marks.len())
                .filter(|&k| marks[k].row == row)
                .map(|k| {
                    let (mx, w) = mark_x(k);
                    (k, (pt.x - mx).abs(), (w * 0.5).max(6.0))
                })
                .filter(|&(_, d, reach)| d <= reach)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, ..)| k)
        };
        // --- operand drag: a press on one of a mark's own rows edits that operand. Tested before
        //     the axis drag below, since the rows stand inside the block that drag reads. ---
        if primary_down && press_in_lane {
            if self.lane_field.is_none() && self.lane_drag.is_none() {
                if let Some(((k, i), o)) = press.filter(|o| del_at(*o).is_none()).and_then(field_at).zip(press) {
                    self.lane_field = Some((marks[k].id, i, o.x, marks[k].fields[i].value));
                    self.lane_focus = Some((marks[k].step, Some(marks[k].id)));
                }
            }
        } else if !primary_down {
            self.lane_field = None;
        }
        if let Some((id, slot, x0, base)) = self.lane_field {
            if let (Some(cur), Some(f)) = (
                resp.interact_pointer_pos().or_else(|| resp.hover_pos()),
                marks.iter().find(|m| m.id == id).and_then(|m| m.fields.get(slot)),
            ) {
                let cur = self.geared(shift, cur, cur);
                let per_px = ((f.max - f.min) as f32 / FIELD_TRAVEL_PX).max(FIELD_MIN_PER_PX);
                let v = (base as f32 + (cur.x - x0) * per_px).round().clamp(f.min as f32, f.max as f32) as u8;
                // Only where it moved: a press that does not drag is how a row is focused, and an
                // edit at the value already there would put an empty step on the undo stack.
                if v != f.value {
                    edits.push(PianoEdit::SetMarkField { id, slot, value: v });
                }
            }
        }
        // And it says it is horizontal with the pointer: which way a number in a box pulls is
        // not guessable from looking at it, and the cursor is where every other tool answers that.
        if self.lane_field.is_some() || resp.hover_pos().is_some_and(|q| field_at(q).is_some()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        // --- a mark moves to another step from anywhere on it but its operand rows and its x. On a
        //     value's bar, under its name, the first motion decides, as on SIDbase's curve plot
        //     dots: sideways moves it, up and down sets the value -- so the press itself sets
        //     nothing, and the mark is locked at the press, so drift after the decision never
        //     changes another. ---
        let on_name = |k: usize, pt: Pos2| mark_x(k).1 >= crate::ts(MARK_NAME_MIN_W) && (chip_top(marks[k].row)..chip_top(marks[k].row) + crate::ts(MARK_TAG_H)).contains(&pt.y);
        let grab_at = |pt: Pos2| -> Option<usize> {
            (lc.contains(pt) && del_at(pt).is_none() && field_at(pt).is_none()).then(|| mark_at(pt)).flatten()
        };
        let fixed = |id: u64| marks.iter().any(|m| m.id == id && m.fixed);
        if primary_down && press_in_lane {
            if self.lane_move.is_none() && self.lane_field.is_none() && self.lane_drag.is_none() && self.lane_pending.is_none() {
                if let Some((k, o)) = press.and_then(|o| grab_at(o).map(|k| (k, o))) {
                    self.lane_focus = Some((marks[k].step, Some(marks[k].id)));
                    // Pressed, a mark is the selection unless it is in it already, so a drag of one
                    // of several moves them all. Shift leaves the selection to the click (below):
                    // held through a drag it is the fine gear.
                    if !pick && !self.lane_sel.contains(&marks[k].id) {
                        self.lane_sel = vec![marks[k].id];
                    }
                    // The one pressed first: it is the one the caller keeps in focus as they move.
                    let pressed = marks[k].id;
                    let mut group: Vec<u64> = self.lane_sel.iter().copied().filter(|&id| id != pressed && !fixed(id) && marks.iter().any(|m| m.id == id)).collect();
                    if !marks[k].fixed {
                        group.insert(0, pressed);
                    }
                    self.lane_group = group;
                    self.lane_sent = (0, false, marks[k].row);
                    if marks[k].scalar.is_some() && !on_name(k, o) {
                        self.lane_pending = Some((marks[k].id, marks[k].step, o));
                    } else if !marks[k].fixed {
                        self.lane_move = Some((marks[k].step, o.x));
                    }
                } else if self.lane_band.is_none() {
                    self.lane_band = press.filter(|o| lc.contains(*o) && del_at(*o).is_none() && field_at(*o).is_none());
                }
            }
            if let (Some((id, step, o)), Some(cur)) = (self.lane_pending, resp.interact_pointer_pos().or_else(|| resp.hover_pos())) {
                if o.distance(cur) > ui.ctx().options(|opt| opt.input_options.max_click_dist) {
                    if (cur.x - o.x).abs() > (cur.y - o.y).abs() && !fixed(id) {
                        self.lane_move = Some((step, o.x));
                    } else {
                        self.lane_drag = Some(id);
                    }
                    self.lane_pending = None;
                }
            }
        } else if !primary_down {
            self.lane_move = None;
            self.lane_group.clear();
            self.lane_pending = None;
            self.lane_drag = None;
        }
        // The marks in hand go as far as the pointer has, the one pressed landing on the grid, and
        // Alt leaves them where they were and puts a copy there instead -- the timeline's Alt+drag
        // of clips.
        if let Some((from, x0)) = self.lane_move {
            if let Some(cur) = resp.interact_pointer_pos().or_else(|| resp.hover_pos()) {
                let delta = on_grid(from as f64 + ((cur.x - x0) / ppb) as f64) as i64 - from;
                let copy = self.mods.copy.held(ui.input(|i| i.modifiers));
                let row = row_at(cur.y);
                if (delta, copy, row) != self.lane_sent && !self.lane_group.is_empty() {
                    edits.push(PianoEdit::MoveMarks { ids: self.lane_group.clone(), delta, copy, row });
                    self.lane_sent = (delta, copy, row);
                }
                ui.ctx().set_cursor_icon(if copy { egui::CursorIcon::Copy } else { egui::CursorIcon::Grabbing });
            }
        } else if self.lane_drag.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        } else if self.lane_field.is_none() && resp.hover_pos().and_then(grab_at).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if let Some(id) = self.lane_drag {
            if let (Some(cur), Some(m)) = (
                resp.interact_pointer_pos().or_else(|| resp.hover_pos()),
                marks.iter().find(|m| m.id == id),
            ) {
                if let Some((value, min, max)) = m.scalar {
                    let drawn = (value as f32 - min as f32) / (max as f32 - min as f32).max(1.0);
                    let cur = self.geared(shift, cur, pos2(cur.x, floor_y(m.row) - drawn * content_h));
                    let t = ((floor_y(m.row) - cur.y) / content_h).clamp(0.0, 1.0);
                    let val = min as f32 + t * (max - min) as f32;
                    edits.push(PianoEdit::SetMark { id, value: val.round() as u8 });
                }
            }
        }
        // Double-click empty grid space draws a note; holding the second click and dragging right
        // sets its length, released without moving it is one step (Cubase). Bound to the second
        // press -- egui reports double_clicked() on the release, which a drag cancels -- so the
        // widget keeps its own previous-press stamp and applies egui's own click thresholds to it.
        // Inside the clip being edited, as against what plays around it (`Around`), which the roll
        // shows and never edits: neither double-click puts anything there.
        let inside = |x: f32| (0.0..total_beats).contains(&beat_of(x));
        // the gate's keys, a gate off's or a gate on's: a click with them held is the gate's, and
        // nothing else's
        let (gate_off, gate_on) = self.mods.gate(held);
        let command = gate_off || gate_on;
        // A note-off's column, where nothing else on the grid is over the point: the step under
        // it, when that step holds one.
        let off_at = |q: Pos2| -> Option<i64> {
            let step = beat_of(q.x).floor() as i64;
            (grid.contains(q) && inside(q.x) && offs.contains(&step) && !taken(q) && hit(q).is_none()).then_some(step)
        };
        if ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary)) {
            // Any press ends a click waiting to open a shadow note's clip: the second press of a
            // double-click draws a note here instead, and any other press is another gesture.
            self.shadow_click = None;
            if let Some(o) = press {
                let (max_delay, max_dist) = ui.ctx().options(|opt| (opt.input_options.max_double_click_delay, opt.input_options.max_click_dist));
                let t = ui.input(|i| i.time);
                let dbl = self.last_press.is_some_and(|(pt, pp)| t - pt < max_delay && pp.distance(o) < max_dist);
                self.last_press = Some((t, o));
                // A row of hits is a drum's, not a pitch, so nothing is drawn while the roll shows them.
                // With Shift the second press draws on every step the pointer goes over, a note a
                // step, over whatever stands there, until the button comes up.
                if dbl && scribble && !hits && grid.contains(o) && inside(o.x) && !taken(o) && link_at(o).is_none() && in_at(o).is_none() {
                    self.scribble = Some((Vec::new(), o));
                } else if dbl && !hits && grid.contains(o) && inside(o.x) && !taken(o) && hit(o).is_none() {
                    self.draw_new = Some((pitch_of(o.y), cell_of(beat_of(o.x)).max(0.0) as i64));
                }
                // On a note it opens what the note stands for: the caller's to say what that is.
                if dbl && self.scribble.is_none() && grid.contains(o) && inside(o.x) && !taken(o) && !command && link_at(o).is_none() && in_at(o).is_none() {
                    if let Some((id, _)) = hit(o) {
                        edits.push(PianoEdit::OpenNote { id });
                    }
                }
                // The same gesture in the lane asks what may go on the step -- the automation
                // sub-lanes' "double-click to add an event", where only the caller knows the list
                // -- and on a step that already holds one it takes that off instead: the x on the
                // block, reached the way a composer reaches everything else.
                if dbl && lc.contains(o) && inside(o.x) && field_at(o).is_none() && del_at(o).is_none() {
                    let (step, row) = (beat_of(o.x).floor() as i64, row_at(o.y));
                    // By the step the gesture landed on, not by proximity: `mark_at` reaches 6px
                    // into the neighbouring column at a narrow zoom, and a double-click on an
                    // empty step must offer what may go there rather than take something off the
                    // step beside it. The pointer's own mark wins where a step carries several.
                    let on = mark_at(o).filter(|&k| marks[k].step == step)
                        .or_else(|| marks.iter().position(|m| m.step == step && m.row == row));
                    // A new one goes on the cell's own step, unless one already stands there.
                    let cell = cell_of(beat_of(o.x)).max(0.0) as i64;
                    let taken_at = |s: i64| marks.iter().any(|m| m.step == s && m.row == row);
                    match on {
                        Some(k) => edits.push(PianoEdit::RemoveMark { id: marks[k].id }),
                        None => edits.push(PianoEdit::OpenOps { step: if taken_at(cell) { step } else { cell }, row }),
                    }
                }
                // On a point, the double-click takes it off. The single press that adds one is
                // taken on a point already, by the drag.
                if dbl && pdel_at(o).is_none() {
                    if let Some(lp) = point_at(o).filter(|lp| !lp.derived) {
                        edits.push(PianoEdit::RemovePoint { id: lp.id });
                    }
                }
            }
        }
        // A click that opens what plays around the clip is that whole gesture, and so is the second
        // click of a double-click that began with it: what it lands on is the other clip's by then
        // -- a mark's remove button, a note's socket -- and nobody aimed at that: a click or a
        // double-click opens the clip.
        let now = ui.input(|i| i.time);
        let mut clicked = resp.clicked();
        if clicked {
            let (max_delay, max_dist) = ui.ctx().options(|o| (o.input_options.max_double_click_delay, o.input_options.max_click_dist));
            clicked = !self.opened_at.take().is_some_and(|(t, p)| now - t < max_delay && resp.interact_pointer_pos().is_some_and(|q| p.distance(q) < max_dist));
        }
        if clicked {
            if let Some(lp) = resp.interact_pointer_pos().and_then(pdel_at) {
                edits.push(PianoEdit::RemovePoint { id: lp.id });
            }
        }
        // The left-edge socket asks, where it was clicked, what its note continues.
        if clicked {
            if let Some(q) = resp.interact_pointer_pos() {
                if let Some(id) = in_at(q) {
                    edits.push(PianoEdit::LinkIn { id, at: q });
                }
            }
        }
        // A click on what plays around the clip edits that instead -- on the lane under it as on its
        // notes. All the roll holds about this one goes first (`let_go`).
        let around_at = |q: Pos2| -> Option<u64> {
            let b = beat_of(q.x);
            ((grid.contains(q) || lc.contains(q)) && !inside(q.x)).then(|| around.spans.iter().find(|s| b >= s.1 && b < s.2).map(|s| s.0)).flatten()
        };
        // A shadow note's bar as drawn, and the shadow under a point where nothing of the clip's own
        // is -- a note, its grips and sockets, a dot or a bend line -- the last drawn first.
        let shadow_bar = |nb: &PianoNote| -> Rect {
            if hits && nb.hit.is_some() {
                return hit_rect(nb);
            }
            let (yt, x0) = (y_top(nb.pitch as f32), x_of(nb.start + nb.late));
            Rect::from_min_max(pos2(x0, yt + 1.0), pos2(x_of(nb.start + nb.len).max(x0 + 2.0), yt + rh - 1.0))
        };
        let shadow_at = |q: Pos2| -> Option<usize> {
            if !grid.contains(q) || taken(q) || hit(q).is_some() || link_at(q).is_some() || in_at(q).is_some() {
                return None;
            }
            // only a hit, while the roll shows them: the rest is drawn dimmed and takes nothing
            around.shadows.iter().rposition(|nb| (!hits || nb.hit.is_some()) && shadow_bar(nb).expand2(vec2(0.0, 1.0)).contains(q))
        };
        // A click on a shadow note edits the clip it belongs to: outside the clip at once, as a click
        // on what plays around it does, and inside it once a double-click can no longer follow --
        // the second press of one draws a note here, over the shadow, and the first click was a
        // click on empty grid like any other. Not with Ctrl, which is the gate's.
        let pass = ui.ctx().cumulative_pass_nr();
        if clicked && !command && !resp.double_clicked() && self.draw_new.is_none() && self.scribble.is_none() {
            if let Some((k, q)) = resp.interact_pointer_pos().and_then(|q| Some((shadow_at(q)?, q))) {
                let id = around.shadows[k].id;
                if inside(q.x) {
                    self.shadow_click = Some((id, self.last_press.map_or(now, |p| p.0), pass));
                } else {
                    clicked = false;
                    self.opened_at = Some((now, q));
                    edits.push(PianoEdit::OpenAround { id });
                    self.let_go();
                }
            }
        }
        if clicked {
            if let Some((id, q)) = resp.interact_pointer_pos().and_then(|q| Some((around_at(q)?, q))) {
                clicked = false;
                self.opened_at = Some((now, q));
                edits.push(PianoEdit::OpenAround { id });
                self.let_go();
            }
        }
        // The click inside waits `SHADOW_WAIT` from its press, the roll asking to be drawn again then.
        // One the roll was not drawn to see fall due -- it closed, or the caller showed something else
        // in its place -- is let go of rather than acted on later.
        if let Some((id, t, seen)) = self.shadow_click {
            let wait = SHADOW_WAIT.min(ui.ctx().options(|o| o.input_options.max_double_click_delay));
            if pass > seen + 1 {
                self.shadow_click = None;
            } else if now - t >= wait {
                clicked = false;
                edits.push(PianoEdit::OpenAround { id });
                self.let_go();
            } else {
                self.shadow_click = Some((id, t, pass));
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait - (now - t)));
            }
        }
        self.hot_shadow = resp.hover_pos().filter(|_| self.drag.is_none() && self.draw_new.is_none() && self.scribble.is_none()).and_then(shadow_at);
        if resp.hover_pos().is_some_and(|q| around_at(q).is_some()) || self.hot_shadow.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // ...and the shadow under the pointer says what it is, in the caller's words (its `label`)
        if let Some(label) = self.hot_shadow.and_then(|k| around.shadows.get(k)).map(|nb| nb.label.clone()).filter(|l| !l.is_empty()) {
            resp.clone().on_hover_text_at_pointer(label);
        }
        // ...and so does a hit, whose diamond has no room for its label
        if hits && self.drag.is_none() {
            if let Some(label) = resp.hover_pos().and_then(hit).and_then(|(id, _)| note_of(id)).map(|nb| nb.label.clone()).filter(|l| !l.is_empty()) {
                resp.clone().on_hover_text_at_pointer(label);
            }
        }
        // The remove button, before the focus below can read the click as "show me this step".
        if clicked {
            if let Some(k) = resp.interact_pointer_pos().and_then(del_at) {
                edits.push(PianoEdit::RemoveMark { id: marks[k].id });
            }
        }
        // A click in the lane focuses whatever is under it (or the bare step), which is what the
        // gutter's editor follows.
        if clicked && resp.interact_pointer_pos().and_then(del_at).is_none() {
            if let Some(q) = resp.interact_pointer_pos().filter(|q| lc.contains(*q)) {
                let step = beat_of(q.x).floor() as i64;
                // The mark's own step when one was hit: a mark sits in a sub-slot of its
                // column, so the column the pointer is over is not always the one it belongs to.
                let at = mark_at(q);
                self.lane_focus = Some((at.map_or(step, |k| marks[k].step), at.map(|k| marks[k].id)));
                // Shift+click puts a mark in the selection or takes it out, a click on one -- on its
                // operand rows too -- makes it the selection, and a click on bare lane empties it.
                match at {
                    Some(k) if pick => {
                        let id = marks[k].id;
                        match self.lane_sel.iter().position(|&s| s == id) {
                            Some(i) => {
                                self.lane_sel.remove(i);
                            }
                            None => self.lane_sel.push(id),
                        }
                    }
                    Some(k) => self.lane_sel = vec![marks[k].id],
                    None if !pick => self.lane_sel.clear(),
                    _ => {}
                }
            }
        }
        // A band dragged out from bare lane selects every mark it touches, in every row, Shift
        // adding them to what was selected.
        let band_slop = ui.ctx().options(|o| o.input_options.max_click_dist);
        let band_r = self.lane_band.and_then(|a| {
            let cur = resp.interact_pointer_pos().or_else(|| resp.hover_pos())?;
            (a.distance(cur) > band_slop).then(|| Rect::from_two_pos(a, cur))
        });
        if !primary_down {
            if let Some(r) = band_r {
                if !pick {
                    self.lane_sel.clear();
                }
                for k in (0..marks.len()).filter(|&k| mark_rect(k).intersects(r)) {
                    if !self.lane_sel.contains(&marks[k].id) {
                        self.lane_sel.push(marks[k].id);
                    }
                }
                // The gutter's editor follows the focus: onto the first mark picked, unless it is
                // on one the pick holds already.
                let sel = &self.lane_sel;
                if !self.lane_focus.and_then(|f| f.1).is_some_and(|m| sel.contains(&m)) {
                    if let Some(k) = (0..marks.len()).filter(|&k| sel.contains(&marks[k].id)).min_by_key(|&k| marks[k].step) {
                        self.lane_focus = Some((marks[k].step, Some(marks[k].id)));
                    }
                }
            }
            self.lane_band = None;
        }
        // A click with the gate's keys is the voice's gate on the cell under the pointer, whatever row
        // it is on -- the step is the voice's, not a pitch's -- and takes off the note-off or the gate
        // on it lands on, since the gesture that adds one removes it. A column one of those stands in
        // is the one meant, wherever the grid's cell starts.
        let on_at = |q: Pos2| -> Option<i64> {
            let step = beat_of(q.x).floor() as i64;
            ons.contains(&step).then_some(step)
        };
        if clicked && !resp.double_clicked() && command {
            if let Some(q) = resp.interact_pointer_pos().filter(|q| grid.contains(*q) && inside(q.x) && !taken(*q) && in_at(*q).is_none()) {
                let step = off_at(q).or_else(|| on_at(q)).unwrap_or_else(|| cell_of(beat_of(q.x)).max(0.0) as i64);
                edits.push(PianoEdit::Gate { step, on: gate_on });
            }
        }
        // A click on a point picks it, Shift putting it in the pick or taking it out; a press that
        // moved was a drag, which no click follows.
        if clicked && !resp.double_clicked() && !command {
            if let Some(lp) = resp.interact_pointer_pos().filter(|q| pdel_at(*q).is_none()).and_then(point_at).filter(|lp| !lp.derived) {
                if !pick {
                    self.point_sel = vec![lp.id];
                    self.selected.clear();
                } else if let Some(i) = self.point_sel.iter().position(|&p| p == lp.id) {
                    self.point_sel.remove(i);
                } else {
                    self.point_sel.push(lp.id);
                    self.point_picks += 1;
                    self.point_pick = Some((self.point_picks, lp.step as f64, lp.value));
                }
            }
        }
        // The points a note carries go with it when it is picked: a note and its points usually
        // travel together.
        let carried = |id: u64| path.points.iter().filter(move |p| !p.derived && p.owner == Some(id)).map(|p| p.id);
        // Plain click selects (Shift toggles); a click on empty grid clears. Only in the note grid.
        if clicked && !resp.double_clicked() && !command
            && resp.interact_pointer_pos().is_some_and(|q| grid.contains(q) && !taken(q) && in_at(q).is_none())
        {
            if let Some(pos) = resp.interact_pointer_pos() {
                match hit(pos) {
                    Some((id, _)) => {
                        if !pick {
                            self.selected.clear();
                            self.selected.push(id);
                            self.point_sel = carried(id).collect();
                        } else if let Some(i) = self.selected.iter().position(|&x| x == id) {
                            self.selected.remove(i);
                            self.point_sel.retain(|p| !carried(id).any(|c| c == *p));
                        } else {
                            self.selected.push(id);
                            self.point_sel.extend(carried(id).filter(|c| !self.point_sel.contains(c)).collect::<Vec<_>>());
                        }
                    }
                    None => {
                        if !pick {
                            self.selected.clear();
                            self.point_sel.clear();
                        }
                    }
                }
                // and where it landed in the window, on a note or not, is the cell a paste starts at
                if inside(pos.x) {
                    self.cell = Some((cell_of(beat_of(pos.x)).max(0.0) as i64, pitch_of(pos.y)));
                }
            }
        }
        // A right-click on a note is about the selection where the note is in it, and otherwise picks
        // the note alone, as a plain click does.
        if resp.secondary_clicked() {
            if let Some(q) = resp.interact_pointer_pos().filter(|q| grid.contains(*q) && !taken(*q)) {
                // as a click does, it puts the cell a paste starts at there
                if inside(q.x) {
                    self.cell = Some((cell_of(beat_of(q.x)).max(0.0) as i64, pitch_of(q.y)));
                }
                match hit(q) {
                    Some((id, _)) => {
                        if !self.selected.contains(&id) {
                            self.selected = vec![id];
                            self.point_sel = carried(id).collect();
                        }
                        edits.push(PianoEdit::NoteMenu { ids: self.selected.clone(), at: q });
                    }
                    None if inside(q.x) => edits.push(PianoEdit::NoteMenu { ids: Vec::new(), at: q }),
                    None => {}
                }
            }
            if let Some((q, k)) = resp.interact_pointer_pos().filter(|q| lc.contains(*q)).and_then(|q| Some((q, mark_at(q)?))) {
                let id = marks[k].id;
                if !self.lane_sel.contains(&id) {
                    self.lane_sel = vec![id];
                }
                edits.push(PianoEdit::MarkMenu { id, ids: self.lane_sel.clone(), at: q });
            }
        }
        if primary_down && press_in_grid {
            // A drag out of the right-edge socket is a connection to what comes next, so it takes
            // the press before the note dispatch can read it as a resize of the note's end.
            if self.link_drag.is_none() {
                if let Some(id) = press.and_then(link_at) {
                    self.link_drag = Some((id, press.unwrap()));
                }
            }
            if let Some((id, _)) = self.link_drag {
                if let Some(cur) = resp.interact_pointer_pos().or_else(|| resp.hover_pos()) {
                    self.link_drag = Some((id, cur));
                }
            }
        } else if !primary_down {
            if let Some((id, at)) = self.link_drag.take() {
                let open = grid.contains(at) && link_at(at).is_none() && hit(at).is_none() && !notes.iter().any(|n| on_note(n, at));
                edits.push(if open { PianoEdit::Unlink { from: id } } else { PianoEdit::Link { from: id, to: link_target(id, at), at } });
            }
        }
        // Drag start: resize an edge, move the selection, or rubber-band select. Primary button
        // only (so a middle-mouse pan never starts a rubber-band), and only in the note grid.
        if resp.drag_started_by(egui::PointerButton::Primary) && press_in_grid && press.and_then(in_at).is_none()
            && self.link_drag.is_none() && self.draw_new.is_none() && self.scribble.is_none() {
            let origin = ui.input(|i| i.pointer.press_origin()).or_else(|| resp.interact_pointer_pos());
            if let Some(origin) = origin {
                self.drag = match hit(origin) {
                    Some((id, Edge::Left)) => Some(Drag::Resize { id, left: true }),
                    Some((id, Edge::Right)) => Some(Drag::Resize { id, left: false }),
                    Some((id, Edge::Body)) => {
                        if !self.selected.contains(&id) {
                            if !pick {
                                self.selected.clear();
                                self.point_sel.clear();
                            }
                            self.selected.push(id);
                            self.point_sel.extend(carried(id).filter(|c| !self.point_sel.contains(c)).collect::<Vec<_>>());
                        }
                        Some(Drag::Move { anchor: origin, base: note_of(id).map_or(0.0, |n| n.start) })
                    }
                    // A note-off's column is dragged sideways; Shift still starts a band anywhere.
                    None => match off_at(origin).filter(|_| !pick) {
                        Some(from) => Some(Drag::Off { from, x0: origin.x }),
                        None => {
                            if !pick {
                                self.selected.clear();
                                self.point_sel.clear();
                            }
                            Some(Drag::Band { anchor: origin })
                        }
                    },
                };
            }
        }

        // Live drag geometry (for the ghost / band overlay), computed each frame from the pointer.
        let cur = resp.interact_pointer_pos();
        let mut band: Option<Rect> = None;
        let mut ghost: Vec<(i32, f64, f64, Color32)> = Vec::new(); // (pitch, start, len, color)
        let mut hit_ghost: Vec<(Rect, Color32)> = Vec::new(); // the hits picked, where the move takes them
        let mut point_ghost: Vec<Pos2> = Vec::new(); // the picked points where a note drag takes them
        let last_step = (total_beats.ceil() as i64 - 1).max(0);
        let off_to = |from: i64, x0: f32, x: f32| (on_grid(from as f64 + ((x - x0) / ppb) as f64) as i64).clamp(0, last_step);
        let mut off_ghost: Option<i64> = None;
        if let (Some(drag), Some(cur)) = (&self.drag, cur) {
            match drag {
                Drag::Band { anchor } => band = Some(Rect::from_two_pos(*anchor, cur)),
                Drag::Off { from, x0 } => off_ghost = Some(off_to(*from, *x0, cur.x)),
                Drag::Move { anchor, base } => {
                    let dstart = on_grid(base + beat_of(cur.x) - beat_of(anchor.x)) - base;
                    // A hit has no pitch on show to move it to: it moves in time alone.
                    let dpitch = if hits { 0 } else { pitch_of(cur.y) - pitch_of(anchor.y) };
                    for &id in &self.selected {
                        if let Some(n) = note_of(id) {
                            if hits {
                                hit_ghost.push((hit_rect(n).translate(vec2(dstart as f32 * ppb, 0.0)), n.color));
                            } else {
                                ghost.push((n.pitch + dpitch, n.start + dstart, n.len, n.color));
                            }
                        }
                    }
                    for lp in path.points.iter().filter(|p| !hits && self.point_sel.contains(&p.id)) {
                        point_ghost.push(pos2(x_of(lp.step as f64 + dstart), y_mid(lp.value + dpitch as f32)));
                    }
                    // Alt leaves the notes where they are and drops copies, as the timeline's
                    // Alt+drag of clips does; held as the drag ends, it decides.
                    if self.mods.copy.held(ui.input(|i| i.modifiers)) {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
                    }
                }
                Drag::Resize { id, left } => {
                    if let Some(n) = note_of(*id) {
                        // Delta from the dragged edge, then applied to every target note (all selected
                        // if the dragged note is in the selection, else just it).
                        let delta = if *left { on_grid(beat_of(cur.x)) - n.start } else { on_grid(beat_of(cur.x)) - (n.start + n.len) };
                        let targets: &[u64] = if self.selected.contains(id) { &self.selected } else { std::slice::from_ref(id) };
                        for tid in targets {
                            if let Some(t) = note_of(*tid) {
                                let (mut s, mut e) = (t.start, t.start + t.len);
                                if *left {
                                    s = (t.start + delta).clamp(0.0, e - 1.0);
                                } else {
                                    e = (e + delta).max(s + 1.0);
                                }
                                ghost.push((t.pitch, s, e - s, t.color));
                            }
                        }
                    }
                }
            }
        }
        // The double-click note follows the pointer while the button is held, and is emitted on
        // release: the caller assigns ids, so there is no note to resize until it has applied this.
        if let Some((pitch, start)) = self.draw_new {
            let at = cur.or_else(|| resp.hover_pos());
            // To the end of the cell the pointer is in; still in the first, the one-step default.
            let len = at.map_or(1, |q| {
                let cell = cell_of(beat_of(q.x)) as i64;
                if cell <= start { 1 } else { cell + quantum as i64 - start }
            });
            if primary_down {
                ghost.push((pitch, start as f64, len as f64, pal.accent));
            } else {
                edits.push(PianoEdit::Draw { pitch, start, len });
                self.draw_new = None;
            }
        }
        // The stroke takes every step from where the pointer was to where it is, the pitch between
        // the two in proportion, so a quick one leaves no step out; a step gone over again takes the
        // pitch it is drawn at last. Emitted on release, as the double-click note is.
        if let Some((mut drawn, mut last)) = self.scribble.take() {
            if let Some(at) = cur.or_else(|| resp.hover_pos()) {
                let (s0, s1) = (beat_of(last.x).floor() as i64, beat_of(at.x).floor() as i64);
                let (p0, p1) = (pitch_of(last.y), pitch_of(at.y));
                let n = (s1 - s0).abs();
                for k in 0..=n {
                    let step = s0 + k * (s1 - s0).signum();
                    let pitch = p0 + ((p1 - p0) as f64 * if n == 0 { 1.0 } else { k as f64 / n as f64 }).round() as i32;
                    if (0.0..total_beats).contains(&(step as f64)) {
                        drawn.retain(|d| d.0 != step);
                        drawn.push((step, pitch.clamp(self.pitch_lo, self.pitch_hi)));
                    }
                }
                last = at;
            }
            if primary_down {
                ghost.extend(drawn.iter().map(|&(step, pitch)| (pitch, step as f64, 1.0, pal.accent)));
                self.scribble = Some((drawn, last));
            } else if !drawn.is_empty() {
                drawn.sort_by_key(|d| d.0);
                edits.push(PianoEdit::DrawSteps { notes: drawn });
            }
        }
        // Drag release: commit the edit.
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            if let (Some(drag), Some(cur)) = (self.drag.take(), resp.interact_pointer_pos()) {
                match drag {
                    Drag::Band { anchor } => {
                        let r = Rect::from_two_pos(anchor, cur);
                        if !pick {
                            self.selected.clear();
                            self.point_sel.clear();
                        }
                        for n in notes.iter().filter(|n| !hits || n.hit.is_some()) {
                            let yt = y_top(n.pitch as f32);
                            let nr = if hits { hit_rect(n) } else { Rect::from_min_max(pos2(x_of(n.start), yt), pos2(x_of(n.start + body(n)), yt + rh)) };
                            if r.intersects(nr) && !self.selected.contains(&n.id) {
                                self.selected.push(n.id);
                            }
                        }
                        // ...and the points it touches, where the lines are being edited, with the
                        // ones the notes it took carry
                        for lp in path.points.iter().filter(|p| !p.derived) {
                            let on = (edit && r.intersects(pt_rect(lp))) || lp.owner.is_some_and(|o| self.selected.contains(&o));
                            if on && !self.point_sel.contains(&lp.id) {
                                self.point_sel.push(lp.id);
                            }
                        }
                        self.point_picks += 1;
                        self.point_pick = Some((self.point_picks, beat_of(cur.x), v_at(cur.y)));
                    }
                    Drag::Off { from, x0 } => {
                        let to = off_to(from, x0, cur.x);
                        if to != from {
                            edits.push(PianoEdit::MoveOff { from, to });
                        }
                    }
                    Drag::Move { anchor, base } => {
                        let dstart = (on_grid(base + beat_of(cur.x) - beat_of(anchor.x)) - base) as i64;
                        let dpitch = if hits { 0 } else { pitch_of(cur.y) - pitch_of(anchor.y) };
                        if dstart != 0 || dpitch != 0 {
                            let copy = self.mods.copy.held(ui.input(|i| i.modifiers));
                            edits.push(PianoEdit::Move { ids: self.selected.clone(), dpitch, dstart, points: self.point_sel.clone(), copy });
                            // predict the new trigger ids so the selection follows the move -- or
                            // goes to the copies -- and the points' with it: theirs are their steps too
                            for id in self.selected.iter_mut().chain(self.point_sel.iter_mut()) {
                                *id = (*id as i64 + dstart).max(0) as u64;
                            }
                        }
                    }
                    Drag::Resize { id, left } => {
                        if let Some(n) = note_of(id) {
                            let delta = (if left { on_grid(beat_of(cur.x)) - n.start } else { on_grid(beat_of(cur.x)) - (n.start + n.len) }) as i64;
                            if delta != 0 {
                                let targets: Vec<u64> = if self.selected.contains(&id) { self.selected.clone() } else { vec![id] };
                                edits.push(PianoEdit::Resize { ids: targets.clone(), left, delta });
                                if left {
                                    // left-resize moves each note's trigger by delta -> its id shifts
                                    for x in self.selected.iter_mut() {
                                        if targets.contains(x) {
                                            *x = (*x as i64 + delta).max(0) as u64;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // What the gesture in hand would sound (`audition`). A press on a note sounds that note, as
        // clicking it to pick it does; a drag that moves notes sounds the earliest of them, where
        // the move takes it, so the place they land can be found by ear.
        self.audition = if let Some((pitch, _)) = self.draw_new.filter(|_| primary_down) {
            Some((None, pitch))
        } else if let Some(&(_, pitch)) = self.scribble.as_ref().filter(|_| primary_down).and_then(|s| s.0.last()) {
            Some((None, pitch))
        } else if let Some(Drag::Move { anchor, .. }) = &self.drag {
            let dpitch = cur.filter(|_| !hits).map_or(0, |c| pitch_of(c.y) - pitch_of(anchor.y));
            self.selected.iter().filter_map(|&id| note_of(id)).min_by(|a, b| a.start.total_cmp(&b.start))
                .map(|n| (Some(n.id), n.pitch + dpitch))
        } else if let Some(Drag::Resize { id, .. }) = &self.drag {
            note_of(*id).map(|n| (Some(n.id), n.pitch))
        } else if primary_down && self.drag.is_none() && self.link_drag.is_none() && !command {
            press.filter(|&o| grid.contains(o) && !taken(o) && in_at(o).is_none() && link_at(o).is_none())
                .and_then(hit).and_then(|(id, _)| note_of(id)).map(|n| (Some(n.id), n.pitch))
        } else {
            None
        };
        // Hover cursor: resize arrows over an edge, a pointing hand over a shadow note, a hand over a
        // note-off's column.
        if self.drag.is_none() {
            if let Some(hp) = resp.hover_pos().filter(|q| !taken(*q) && in_at(*q).is_none()) {
                if matches!(hit(hp), Some((_, Edge::Left)) | Some((_, Edge::Right))) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                } else if self.hot_shadow.is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                } else if off_at(hp).is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
            }
        } else if off_ghost.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }

        // ================= render =================
        p.rect_filled(rect, CornerRadius::ZERO, pal.window);
        p.rect_filled(grid, CornerRadius::ZERO, pal.well);

        let top_row = tp.ceil() as i32;
        let bot_row = (tp - grid.height() / rh).floor() as i32 - 1;

        // rows: black-key stripes + separators
        let gutter = Rect::from_min_max(pos2(rect.left(), grid.top()), pos2(grid.left(), rect.bottom()));
        p.rect_filled(gutter, CornerRadius::ZERO, pal.header);
        let in_range = |pitch: i32| (self.pitch_lo..=self.pitch_hi).contains(&pitch);
        for pitch in bot_row..=top_row {
            if !in_range(pitch) {
                continue;
            }
            let yt = y_top(pitch as f32);
            let row = Rect::from_min_max(pos2(grid.left(), yt), pos2(grid.right(), yt + rh));
            // A black key's row is darker, as the key is: shading it lighter than the white rows
            // inverts the keyboard the gutter draws right beside it.
            if is_black(pitch, self.key_origin) {
                p.rect_filled(row, CornerRadius::ZERO, Color32::from_black_alpha(70));
            }
            let octave_edge = (pitch - self.key_origin).rem_euclid(12) == 0;
            let sep = if octave_edge { pal.line } else { pal.grid };
            p.line_segment([pos2(grid.left(), yt), pos2(grid.right(), yt)], Stroke::new(1.0, sep));
        }
        // The keyboard, drawn as a piano keyboard turned on its side, and only the notes a clip can
        // hold. A black key is its own row and 60% of the column; a white key is its own row plus
        // half of each black row beside it, so the seven whites of an octave share its twelve rows
        // as a piano's do, and every key's middle stays on its own row. Fronts to the right, facing
        // the notes they stand for.
        let keys = Rect::from_min_max(pos2(rect.left(), grid.top()), pos2(grid.left() - 1.0, grid.bottom()));
        let pk = ui.painter_at(keys);
        let black = |pitch: i32| in_range(pitch) && is_black(pitch, self.key_origin);
        let key_rect = |pitch: i32| -> Rect {
            let yt = y_top(pitch as f32);
            if black(pitch) {
                Rect::from_min_max(pos2(keys.left(), yt + 0.5), pos2(keys.left() + keys.width() * 0.6, yt + rh - 0.5))
            } else {
                let top = if black(pitch + 1) { yt - rh * 0.5 } else { yt };
                let bottom = if black(pitch - 1) { yt + rh * 1.5 } else { yt + rh };
                Rect::from_min_max(pos2(keys.left(), top), pos2(keys.right(), bottom))
            }
        };
        let front = CornerRadius { nw: 0, ne: 2, sw: 0, se: 2 };
        self.last_keys.clear();
        // Whites first, then the lines between them, then the blacks over both: the lines run
        // under the black keys, never through them, and a white drawn after a line would cover it.
        let span = bot_row - 1..=top_row + 1;
        let whites: Vec<i32> = span.clone().filter(|&n| in_range(n) && !black(n)).collect();
        // The caller's playing range is drawn lighter than the rest of the keyboard.
        let marked = |pitch: i32| self.key_marks.iter().any(|m| m.0 == pitch);
        let ranged = !self.key_marks.is_empty();
        for &pitch in &whites {
            let r = key_rect(pitch);
            pk.rect_filled(r, front, Color32::from_gray(if !ranged { 222 } else if marked(pitch) { 236 } else { 205 }));
            if let Some(&(_, c)) = self.lit.iter().find(|l| l.0 == pitch) {
                pk.rect_filled(r, front, c);
            }
            if (pitch - self.key_origin).rem_euclid(12) == 0 && r.height() >= 9.0 {
                let yt = y_top(pitch as f32);
                pk.text(pos2(r.right() - 3.0, yt + rh / 2.0), egui::Align2::RIGHT_CENTER,
                        format!("C{}", (pitch - self.key_origin).div_euclid(12)),
                        FontId::monospace((rh - 1.0).clamp(7.0, crate::ts(11.0).max(7.0))), Color32::from_gray(95));
            }
        }
        for &pitch in &whites {
            let r = key_rect(pitch);
            pk.line_segment([r.left_top(), r.right_top()], Stroke::new(1.0, Color32::from_gray(150)));
        }
        for pitch in span.filter(|&n| black(n)) {
            let r = key_rect(pitch);
            pk.rect_filled(r, front, Color32::from_gray(if !ranged { 40 } else if marked(pitch) { 56 } else { 30 }));
            if let Some(&(_, c)) = self.lit.iter().find(|l| l.0 == pitch) {
                pk.rect_filled(r, front, c);
            }
        }
        // What plays each marked key, printed at its back, where a black key still is one; the key
        // held down outlined; and the range barred down the keyboard's back edge.
        for (pitch, text) in &self.key_marks {
            let r = key_rect(*pitch);
            if in_range(*pitch) && keys.intersects(r) && rh >= 7.0 {
                let ink = if black(*pitch) { Color32::from_gray(225) } else { Color32::from_gray(30) };
                pk.text(pos2(keys.left() + 4.0, y_top(*pitch as f32) + rh / 2.0), egui::Align2::LEFT_CENTER, text,
                        FontId::monospace((rh - 1.0).clamp(6.0, crate::ts(9.0).max(6.0))), ink);
            }
        }
        if let Some(r) = self.pressed_key.filter(|&p| in_range(p)).map(key_rect) {
            pk.rect_stroke(r, front, Stroke::new(2.0, pal.accent), egui::StrokeKind::Inside);
        }
        if let (Some(lo), Some(hi)) = (self.key_marks.iter().map(|m| m.0).min(), self.key_marks.iter().map(|m| m.0).max()) {
            let (top, bottom) = (y_top(hi as f32).max(keys.top()), (y_top(lo as f32) + rh).min(keys.bottom()));
            if bottom > top {
                pk.rect_filled(Rect::from_min_max(pos2(keys.left(), top), pos2(keys.left() + 2.0, bottom)), CornerRadius::ZERO, pal.accent);
            }
        }
        for pitch in (bot_row - 1..=top_row + 1).filter(|&n| in_range(n)) {
            let r = key_rect(pitch);
            if keys.intersects(r) {
                self.last_keys.push((pitch, r.intersect(keys)));
            }
        }
        // Which row the pointer is on, marked beside the keyboard as a bar the row's height, on the
        // seam between the keys and the notes.
        self.last_hover_key = resp.hover_pos()
            .filter(|q| q.y >= grid.top() && q.y < grid.bottom() && q.x >= keys.left() && q.x < grid.right())
            .map(|q| pitch_of(q.y))
            .filter(|&pitch| in_range(pitch))
            .map(|pitch| {
                let yt = y_top(pitch as f32);
                (pitch, Rect::from_min_max(pos2(keys.right() - 3.0, yt), pos2(keys.right() + 1.0, yt + rh)))
            });
        if let Some((_, r)) = self.last_hover_key {
            ui.painter_at(Rect::from_min_max(keys.min, pos2(grid.left() + 1.0, grid.bottom()))).rect_filled(r, CornerRadius::ZERO, pal.accent);
        }

        // the loop's points on the ruler, under its ticks and numbers, as the timeline has them
        if let Some((la, lr, lb, on)) = self.loop_marks {
            let ruler = Rect::from_min_max(pos2(grid.left(), rect.top()), pos2(rect.right(), grid.top()));
            let x = |t: f64| x_of(t - start_beat);
            crate::clip_lane::paint_ruler_loop(&ui.painter_at(ruler), pal, ruler, grid.left(), rect.right(), (x(la), x(lr), x(lb)), on);
        }
        // vertical grid: per beat, heavier per bar, thinned as the timeline's is when zoomed out;
        // shade past the clip end
        let bpb = self.beats_per_bar.max(1) as f64;
        let (line_stride, label_stride) = crate::clip_lane::grid_strides(ppb, self.group, self.beats_per_bar);
        let first_beat = sb.floor() as i64;
        let last_beat = (sb + (grid.width() / ppb) as f64).ceil() as i64;
        self.last_lines.clear();
        self.last_labels.clear();
        for b in first_beat..=last_beat {
            if start_beat + (b as f64) < 0.0 {
                continue;
            }
            let x = x_of(b as f64);
            // Number bars by absolute position (clip start + local), so the roll ruler matches the
            // main timeline's bar numbers rather than restarting at 1 per clip.
            let ab = start_beat + b as f64;
            let bar_edge = ab.rem_euclid(bpb) == 0.0;
            let bar = (ab / bpb) as i64;
            if (ab as i64) % line_stride != 0 {
                continue;
            }
            // this view's bars stay the darker line and its beats the brighter, a group's between
            let group_edge = self.group > 1 && (ab as i64) % self.group as i64 == 0;
            let col = if bar_edge { pal.line } else if group_edge { crate::util::lerp_col(pal.line, pal.grid, 0.5) } else { pal.grid };
            pc.line_segment([pos2(x, grid.top()), pos2(x, grid.bottom())], Stroke::new(1.0, col));
            // ...and the ruler marks it as the timeline's does, a bar the strip's height
            let (share, tick) = crate::clip_lane::ruler_tick(pal, ab as i64, self.group, self.beats_per_bar);
            pc.line_segment([pos2(x, grid.top() - crate::ts(RULER_H) * share), pos2(x, grid.top())], Stroke::new(1.0, tick));
            self.last_lines.push((ab, x, bar_edge));
            if bar_edge && bar % label_stride == 0 {
                self.last_labels.push((ab, x));
                pc.text(pos2(x + 3.0, rect.top() + crate::ts(RULER_H) / 2.0), egui::Align2::LEFT_CENTER, format!("{}", (ab / bpb) as i64 + 1), crate::mono(10.0), pal.text_dim);
            }
        }
        if total_beats > 0.0 {
            let xe = x_of(total_beats);
            if xe < grid.right() {
                pc.rect_filled(Rect::from_min_max(pos2(xe, grid.top()), grid.max), CornerRadius::ZERO, Color32::from_black_alpha(70));
            }
        }
        let xs = x_of(0.0);
        if xs > grid.left() {
            pc.rect_filled(Rect::from_min_max(grid.min, pos2(xs, grid.bottom())), CornerRadius::ZERO, Color32::from_black_alpha(70));
        }
        // Note-offs and gate ons: a faint wash down the whole column, at every pitch, red and green.
        // The green is the brighter colour, so it washes thinner to stand as faint as the red. A
        // note-off in hand is drawn where it would land.
        self.last_offs.clear();
        self.last_ons.clear();
        let off_col = |st: i64| Rect::from_min_max(pos2(x_of(st as f64), grid.top()), pos2(x_of(st as f64 + 1.0).max(x_of(st as f64) + 2.0), grid.bottom()));
        for (cols, wash, drawn) in [(offs, pal.warn.gamma_multiply(0.10), &mut self.last_offs), (ons, pal.ok.gamma_multiply(0.07), &mut self.last_ons)] {
            for &st in cols {
                let r = off_col(st);
                if r.right() < grid.left() || r.left() > grid.right() {
                    continue;
                }
                pc.rect_filled(r, CornerRadius::ZERO, wash);
                drawn.push((st, r.intersect(grid)));
            }
        }
        if let Some(to) = off_ghost {
            let r = off_col(to);
            pc.rect_filled(r, CornerRadius::ZERO, pal.warn.gamma_multiply(0.3));
            pc.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, pal.warn), egui::StrokeKind::Inside);
        }

        // What plays around the clip, dimmed under it: each thing's name where it enters the view,
        // its notes and the lines that bend them. The one under the pointer lifts, which is what
        // says a click there edits it.
        self.last_around.clear();
        self.last_spans_around.clear();
        let hot_span = resp.hover_pos().and_then(around_at);
        for (id, from, to, name) in &around.spans {
            let (x0, x1) = (x_of(*from).max(grid.left()), x_of(*to).min(grid.right()));
            if x1 <= x0 {
                continue;
            }
            let r = Rect::from_min_max(pos2(x0, grid.top()), pos2(x1, grid.bottom()));
            let hot = hot_span == Some(*id);
            if hot {
                pc.rect_filled(r, CornerRadius::ZERO, Color32::from_white_alpha(10));
            }
            pc.with_clip_rect(r.intersect(pc.clip_rect()))
                .text(pos2(x0 + 3.0, grid.top() + 2.0), egui::Align2::LEFT_TOP, name, crate::mono(9.0), pal.text_dim.gamma_multiply(if hot { 1.0 } else { 0.6 }));
            self.last_spans_around.push((*id, r));
        }
        for nb in &around.notes {
            let yt = y_top(nb.pitch as f32);
            let (x0, x1) = (x_of(nb.start + nb.late), x_of(nb.start + nb.len));
            let dim = nb.color.gamma_multiply(if hot_span == Some(nb.id) { 0.55 } else { 0.3 });
            if hits && nb.hit.is_some() {
                let r = hit_rect(nb);
                if r.right() < grid.left() || r.left() > grid.right() || row_of(nb) < bot_row || row_of(nb) > top_row {
                    continue;
                }
                pc.add(egui::Shape::convex_polygon(diamond(r), dim, Stroke::NONE));
                self.last_around.push((nb.id, r));
                continue;
            }
            if x1 < grid.left() || x0 > grid.right() || nb.pitch < bot_row || nb.pitch > top_row {
                continue;
            }
            let bar = Rect::from_min_max(pos2(x0, yt + 1.0), pos2(x1.max(x0 + 2.0), yt + rh - 1.0));
            pc.rect_filled(bar, CornerRadius::same(2), dim);
            self.last_around.push((nb.id, bar));
        }
        let pg_around = ui.painter_at(grid);
        for l in around.lines.iter().filter(|_| !hits) {
            let pts: Vec<Pos2> = l.iter().map(|&(s, v)| pos2(x_of(s), grid.top() + (tp - v) * rh + rh * 0.5)).collect();
            pg_around.add(egui::Shape::line(pts, Stroke::new(1.0, Color32::from_white_alpha(70))));
        }
        // The shadow notes, outlined in their own colour under the clip's notes, and the notes of
        // the one a click would open lifted.
        self.last_shadows.clear();
        let hot_id = self.hot_shadow.and_then(|k| around.shadows.get(k)).map(|nb| nb.id);
        for (k, nb) in around.shadows.iter().enumerate() {
            let bar = shadow_bar(nb);
            if row_of(nb) < bot_row || row_of(nb) > top_row || bar.right() < grid.left() || bar.left() > grid.right() {
                continue;
            }
            let hot = hot_id == Some(nb.id);
            // Another voice's hit: filled faintly in its own colour and edged in it, so where it comes
            // from shows.
            if hits && nb.hit.is_some() {
                pg_around.add(egui::Shape::convex_polygon(diamond(bar), nb.color.gamma_multiply(if hot { 0.6 } else { 0.38 }),
                                                          Stroke::new(1.0, nb.color.gamma_multiply(if hot { 1.0 } else { 0.85 }))));
                self.last_shadows.push((k, bar.intersect(grid)));
                continue;
            }
            if hot {
                pg_around.rect_filled(bar, CornerRadius::same(2), nb.color.gamma_multiply(0.15));
            }
            // Dashed, so a shadow never reads as a tail or a release, which are outlined in their
            // note's colour, solid. Beside hits, dimmed further: it takes nothing then.
            let r = bar.shrink(0.5);
            pg_around.extend(egui::Shape::dashed_line(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
                                                      Stroke::new(1.0, nb.color.gamma_multiply(if hot { 1.0 } else if hits { 0.3 } else { 0.6 })), 3.0, 2.0));
            if !hits {
                self.last_shadows.push((k, bar.intersect(grid)));
            }
        }
        // The ghost notes, dashed as the shadow notes are and filled faintly too. One too narrow for
        // its dashes to read -- a run a frame or two long -- is filled alone, a little stronger.
        // Beside hits, dimmed further.
        for nb in &around.ghosts {
            let bar = shadow_bar(nb);
            if nb.pitch < bot_row || nb.pitch > top_row || bar.right() < grid.left() || bar.left() > grid.right() {
                continue;
            }
            let a = if hits { 0.5 } else { 1.0 };
            if bar.width() < 8.0 {
                pg_around.rect_filled(bar, CornerRadius::same(1), nb.color.gamma_multiply(0.45 * a));
                continue;
            }
            pg_around.rect_filled(bar, CornerRadius::same(2), nb.color.gamma_multiply(0.2 * a));
            let r = bar.shrink(0.5);
            pg_around.extend(egui::Shape::dashed_line(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
                                                      Stroke::new(1.0, nb.color.gamma_multiply(0.7 * a)), 3.0, 2.0));
        }

        // notes: colored bar + label; selected notes get a bright border
        let mut conns: Vec<(Pos2, Pos2, Color32, bool, Option<Pos2>)> = Vec::new();
        self.last_notes.clear();
        self.last_note_text.clear();
        self.last_note_runs.clear();
        self.last_links.clear();
        self.last_ins.clear();
        self.last_grips.clear();
        self.last_ramps.clear();
        self.last_joins.clear();
        self.last_conns.clear();
        self.last_spans.clear();
        // What a press where the pointer is would take, asked once a frame rather than once a note:
        // a connect socket, or the grip of a note.
        let hover_link = resp.hover_pos().and_then(link_at);
        let hover_in = resp.hover_pos().and_then(in_at);
        let hover_grip = resp.hover_pos().filter(|q| !taken(*q) && in_at(*q).is_none()).and_then(|q| match hit(q) {
            Some((id, Edge::Left)) => Some((id, true)),
            Some((id, Edge::Right)) => Some((id, false)),
            _ => None,
        });
        // The picked notes, a hit's as a diamond, for their halos once every note is drawn.
        let mut halos: Vec<(Rect, bool)> = Vec::new();
        for nb in notes {
            if row_of(nb) < bot_row || row_of(nb) > top_row {
                continue;
            }
            let yt = y_top(nb.pitch as f32);
            let (x0, x1) = (x_of(nb.start + nb.late), x_of(nb.start + nb.len));
            if hits {
                if nb.hit.is_some() {
                    let r = hit_rect(nb);
                    if r.right() >= grid.left() && r.left() <= grid.right() {
                        let edge = if self.selected.contains(&nb.id) { Stroke::new(2.0, Color32::WHITE) } else { Stroke::new(1.0, Color32::from_black_alpha(90)) };
                        pc.add(egui::Shape::convex_polygon(diamond(r), nb.color, edge));
                        self.last_notes.push((nb.id, r));
                        if self.selected.contains(&nb.id) {
                            halos.push((r, true));
                        }
                    }
                } else if x1 >= grid.left() && x0 <= grid.right() {
                    // What else the voice plays, drawn as what plays around the clip is: it takes
                    // nothing while the roll shows hits.
                    pc.rect_filled(Rect::from_min_max(pos2(x0, yt + 1.0), pos2(x1.max(x0 + 2.0), yt + rh - 1.0)), CornerRadius::same(2), nb.color.gamma_multiply(0.3));
                }
                continue;
            }
            // A note with an end sounds on past it while its release does.
            let release = nb.tail.last().map(|p| p.0).filter(|&e| !nb.open && e > nb.len);
            if release.map_or(x1, |e| x_of(nb.start + e)) < grid.left() || x0 > grid.right() {
                continue;
            }
            // A strip lit at each point of `tail` by its level and blended between them, held at
            // the first and the last out to its own ends; flat where there are none. Outlined
            // faintly, so where it ends still reads once it has faded to nothing.
            let strip = |r: Rect| {
                let dim = nb.color.gamma_multiply(0.30);
                if let (Some(&(_, first)), Some(&(_, last))) = (nb.tail.first(), nb.tail.last()) {
                    let x_at = |s: f64| x_of(nb.start + s).clamp(r.left(), r.right());
                    let mut m = egui::Mesh::default();
                    let pts = std::iter::once((r.left(), first))
                        .chain(nb.tail.iter().map(|&(s, l)| (x_at(s), l)))
                        .chain(std::iter::once((r.right(), last)));
                    for (x, l) in pts {
                        let c = dim.gamma_multiply(l.clamp(0.0, 1.0));
                        let i = m.vertices.len() as u32;
                        m.colored_vertex(pos2(x, r.top()), c);
                        m.colored_vertex(pos2(x, r.bottom()), c);
                        if i > 0 {
                            m.add_triangle(i - 2, i - 1, i);
                            m.add_triangle(i - 1, i, i + 1);
                        }
                    }
                    pc.add(egui::Shape::mesh(m));
                } else {
                    pc.rect_filled(r, CornerRadius::same(2), dim);
                }
                pc.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, nb.color.gamma_multiply(TAIL_EDGE)), egui::StrokeKind::Inside);
            };
            // An open note is a trigger, not a length: solid for its own step, then a dim tail
            // out to where it stops sounding. The bar an authored note draws is the whole span,
            // and its release, where it has one, a tail after it.
            // ...and how far right the note draws, tail or release included.
            let (bar, reach) = if nb.open {
                let tail = Rect::from_min_max(pos2(x0, yt + 1.0), pos2(x1.max(x0 + 2.0), yt + rh - 1.0));
                strip(tail);
                (Rect::from_min_max(pos2(x0, yt + 1.0), pos2(x_of(nb.start + 1.0).clamp(x0 + 2.0, tail.right()), yt + rh - 1.0)), tail.right())
            } else {
                let bar = Rect::from_min_max(pos2(x0, yt + 1.0), pos2(x1.max(x0 + 2.0), yt + rh - 1.0));
                let reach = release.map_or(bar.right(), |e| {
                    let r = Rect::from_min_max(pos2(x1, yt + 1.0), pos2(x_of(nb.start + e).max(x1 + 2.0), yt + rh - 1.0));
                    strip(r);
                    r.right()
                });
                (bar, reach)
            };
            // A note reached by a slide is not itself until it arrives: the bar is faint over the
            // ramp and solid after it.
            let arrive = nb.lead.map(|over| x_of(nb.start + over.min(nb.len.max(1.0))).min(bar.right()));
            if let Some(end) = arrive {
                let ramp = Rect::from_min_max(bar.min, pos2(end, bar.max.y));
                self.last_ramps.push((nb.id, ramp));
                pc.rect_filled(bar, CornerRadius::same(2), nb.color.gamma_multiply(0.30));
                pc.rect_filled(Rect::from_min_max(pos2(end, bar.top()), bar.max), CornerRadius::same(2), nb.color);
            } else {
                pc.rect_filled(bar, CornerRadius::same(2), nb.color);
            }
            if nb.joined {
                self.last_joins.push(nb.id);
            }
            // The connection, drawn as the pitch actually travels: out of the note it continues
            // from, across whatever gap is between them, then to this note's own pitch -- jumping
            // at its start if it is tied, ramping to the arrival if it slides. Drawn from the
            // source note and not from this note's left edge, or a line between two notes that do
            // not touch begins in mid-air.
            if nb.joined || nb.lead.is_some() {
                let y1 = bar.center().y;
                let src = nb.from.and_then(note_of);
                let start = match src {
                    // Out of the source note's own connect socket, centre to centre: that is where
                    // the gesture starts, and a line that starts anywhere else reads as loose.
                    Some(sn) => link_rect(sn).center(),
                    // Nothing before it on screen: come in from the edge at this note's own pitch,
                    // which says "from what was already sounding" without inventing a source.
                    None => pos2((bar.left() - rh * 1.5).max(grid.left()), y1),
                };
                // Into the note, at its start. A cable that stops short of the thing it plugs into
                // reads as loose, and for a slide a far end at the arrival would sit, on a long
                // slide, most of a note away from the note it connects to. How long the slide takes
                // is the bar's own business: it is faint until it arrives, which is where that
                // belongs.
                let land = pos2(bar.left(), y1);
                let over = nb.lead.is_some_and(|o| o > nb.len.max(1.0));
                // Held back to after every note is drawn. Drawn here, a connection would go under
                // the sockets of its own note and of every note drawn after it.
                conns.push((start, land, nb.color, src.is_some(), over.then(|| pos2(bar.right(), y1))));
                self.last_conns.push((nb.id, start, land, over));
            }
            let sel = self.selected.contains(&nb.id);
            let border = if sel { Stroke::new(2.0, Color32::WHITE) } else { Stroke::new(1.0, Color32::from_black_alpha(90)) };
            pc.rect_stroke(bar, CornerRadius::same(if nb.joined { 0 } else { 2 }), border, egui::StrokeKind::Inside);
            if sel {
                halos.push((bar, false));
            }
            // The label runs on over the tail or the release, in ink of its own there: that part is
            // drawn dark whatever the note's colour.
            let solid = bar.shrink(2.0);
            let dim = Rect::from_min_max(pos2(bar.right(), solid.top()), pos2(reach - 2.0, solid.bottom()));
            let span = if dim.width() > 0.0 { solid.union(dim) } else { solid };
            if !nb.label.is_empty() && rh >= 8.0 && span.width() > 14.0 {
                // Clear of the start's grip, and of the socket just inside it on a note with nothing
                // before it.
                let inside = if nb.from.is_none() { in_rect(nb).right() } else { f32::MIN };
                let lx = (bar.left() + GRIP_W).max(inside) + 3.0;
                let font = FontId::monospace((rh - 3.0).clamp(7.0, crate::ts(11.0).max(7.0)));
                let fade = |c: Color32| if nb.label_faint { c.gamma_multiply(0.45) } else { c };
                // The connect socket stands at a note's end, and its grip past it, where a label
                // running on over the release would pass under them: the word that would, and what
                // follows, start past both.
                let chars: Vec<char> = nb.label.chars().collect();
                let cw = pc.layout_no_wrap(nb.label.clone(), font.clone(), Color32::WHITE).size().x / chars.len().max(1) as f32;
                let lr = link_rect(nb);
                let past = lr.right() + GRIP_W;
                let under = !edit && lx < lr.left() && lx + cw * chars.len() as f32 > lr.left() - 1.0 && past + 3.0 < span.right();
                let runs: Vec<(String, f32)> = if under {
                    let c = (((lr.left() - 1.0 - lx) / cw).floor().max(0.0) as usize).min(chars.len());
                    let k = chars[..c].iter().rposition(|&ch| ch == ' ').map_or(0, |i| i + 1);
                    vec![(chars[..k].iter().collect::<String>().trim_end().to_string(), lx),
                         (chars[k..].iter().collect::<String>().trim_start().to_string(), past + 3.0)]
                } else {
                    vec![(nb.label.clone(), lx)]
                };
                let mut text = Rect::NOTHING;
                for (run, x) in runs.iter().filter(|r| !r.0.is_empty()) {
                    let mut at = Rect::NOTHING;
                    for (r, ink) in [(solid, ink_on(nb.color)), (dim, pal.text)] {
                        if r.width() > 0.0 {
                            at = pc.with_clip_rect(r.intersect(pc.clip_rect()))
                                .text(pos2(*x, bar.center().y), egui::Align2::LEFT_CENTER, run, font.clone(), fade(ink));
                        }
                    }
                    self.last_note_runs.push((nb.id, at));
                    text = text.union(at);
                }
                self.last_note_text.push((nb.id, nb.label.clone(), span, text));
            }
            self.last_notes.push((nb.id, bar));
            // The note's whole span, which for a bare trigger is not its bar: the bar is a
            // one-step head and the span runs on to wherever it stops sounding.
            self.last_spans.push((nb.id, Rect::from_min_max(pos2(x0, bar.top()), pos2(x1.max(x0 + 2.0), bar.bottom()))));
            let near = resp.hover_pos().is_some_and(|q| on_note(nb, q));
            // The grips, while the pointer is on the note: what a composer takes hold of to lengthen
            // or shorten it, drawn as the kit's other grips are (`resize::h_resize_grip`), under the
            // sockets, which are buttons. Its start has one only where a press there takes it.
            for (left, on) in [(true, start_grip(nb)), (false, true)] {
                let g_hot = hover_grip == Some((nb.id, left));
                if on && (near || g_hot) {
                    let gr = if left {
                        Rect::from_min_max(bar.min, pos2((bar.left() + GRIP_W).min(bar.right()), bar.bottom()))
                    } else {
                        Rect::from_min_max(pos2((bar.right() - GRIP_W).max(bar.left()), bar.top()), bar.max)
                    };
                    let (c, h) = (gr.center(), (gr.height() * 0.3).max(2.0));
                    pc.line_segment([pos2(c.x, c.y - h), pos2(c.x, c.y + h)],
                                    Stroke::new(2.0, ink_on(nb.color).gamma_multiply(if g_hot { 1.0 } else { 0.6 })));
                    self.last_grips.push((nb.id, left, gr));
                }
            }
            // The tie/glide socket on the right end, where a connection to the next note starts.
            let lr = link_rect(nb);
            if !edit {
                let l_hot = hover_link == Some(nb.id) || self.link_drag.is_some_and(|(id, _)| id == nb.id);
                pc.rect_filled(lr, CornerRadius::same(2), if l_hot { pal.accent } else { pal.control });
                pc.rect_stroke(lr, CornerRadius::same(2),
                               Stroke::new(1.0, ink_on(nb.color).gamma_multiply(if l_hot { 1.0 } else { 0.6 })),
                               egui::StrokeKind::Inside);
                self.last_links.push((nb.id, lr));
            }
            if !edit && nb.from.is_none() {
                let ir = in_rect(nb);
                let i_hot = hover_in == Some(nb.id);
                pc.rect_filled(ir, CornerRadius::same(2), if i_hot { pal.accent } else { pal.control });
                pc.rect_stroke(ir, CornerRadius::same(2),
                               Stroke::new(1.0, ink_on(nb.color).gamma_multiply(if i_hot { 1.0 } else { 0.6 })),
                               egui::StrokeKind::Inside);
                self.last_ins.push((nb.id, ir));
            }
        }
        // Over the notes beside them, so a dense passage cannot hide which are picked.
        let now = ui.input(|i| i.time);
        for (r, hit) in halos {
            if hit {
                crate::util::halo_diamond(&pc, r, Color32::WHITE, 4.0, now);
            } else {
                crate::util::halo(&pc, r, CornerRadius::same(2), Color32::WHITE, 4.0, now);
            }
        }

        // The cell a paste starts at, over the notes, since it may stand on one.
        if let Some((s, p)) = self.cell {
            let r = Rect::from_min_max(pos2(x_of(s as f64), y_top(p as f32)), pos2(x_of(s as f64 + quantum), y_top(p as f32) + rh));
            pc.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, pal.accent), egui::StrokeKind::Inside);
        }

        // The connections, over every note and socket: a line that disappears under the thing it
        // is pointing at is not a connection anyone can follow. A dot at each end, so one reads as
        // one at any zoom -- a tie's whole mark is otherwise a step of a few pixels.
        for (start, land, col, has_src, over) in conns {
            pc.line_segment([start, land], Stroke::new(2.0, col));
            if has_src {
                pc.circle_filled(start, 3.0, col);
            }
            pc.circle_filled(land, 3.0, col);
            if let Some(at) = over {
                // It does not arrive inside its own note: mark that with a dot in the warning colour
                // rather than draw a ramp that stops where the note does, which reads as an arrival
                // that never happens.
                pc.circle_filled(at, 2.5, pal.warn);
            }
        }

        // The pitch lines, over the bars they strike through. Light on a dark edge, so one reads
        // on a note of any colour and on the empty grid a slide crosses between notes -- and while
        // they are edited, the caller's reference faint behind them.
        let pg = ui.painter_at(grid);
        self.last_reference.clear();
        if edit {
            for l in &path.reference {
                let pts: Vec<Pos2> = l.iter().map(|&(s, v)| pos2(x_of(s), y_mid(v))).collect();
                if pts.len() >= 2 {
                    pg.add(egui::Shape::line(pts.clone(), Stroke::new(1.5, pal.accent.gamma_multiply(0.6))));
                }
                self.last_reference.push(pts);
            }
        }
        self.last_point_lines.clear();
        for l in &shown {
            let pts: Vec<Pos2> = l.iter().map(|&(s, v)| pos2(x_of(s), y_mid(v))).collect();
            if pts.len() >= 2 {
                pg.add(egui::Shape::line(pts.clone(), Stroke::new(3.5, Color32::from_black_alpha(150))));
                pg.add(egui::Shape::line(pts.clone(), Stroke::new(1.5, pal.text)));
            }
            self.last_point_lines.push(pts);
        }
        self.last_points.clear();
        self.last_point_dels.clear();
        {
            // The remove button stands beside the point under the pointer, and the pointer on the
            // button still counts as on the point, or reaching for it would take it away.
            let held = self.point_drag.map(|(id, _)| id);
            let hot = resp.hover_pos().and_then(|q| point_at(q).or_else(|| pdel_at(q))).map(|lp| lp.id).or(held);
            for lp in path.points.iter().filter(|lp| !hits && (edit || lp.warn)) {
                let r = pt_rect(lp);
                let lit = hot == Some(lp.id);
                if lp.derived {
                    pg.circle_filled(r.center(), POINT_R, Color32::from_black_alpha(150));
                    pg.circle_stroke(r.center(), POINT_R - 0.5, Stroke::new(1.5, if lit { pal.accent } else { pal.text }));
                } else {
                    pg.circle_filled(r.center(), POINT_R + 1.0, Color32::from_black_alpha(150));
                    pg.circle_filled(r.center(), POINT_R, if lit { pal.accent } else if lp.warn { pal.warn } else { pal.text });
                }
                // Picked, it is ringed white, as a picked note is outlined.
                if self.point_sel.contains(&lp.id) {
                    pg.circle_stroke(r.center(), POINT_R + 2.5, Stroke::new(1.5, Color32::WHITE));
                }
                self.last_points.push((lp.id, r));
                // What it reads, below and to the right of it, while it is the one under the
                // pointer or in hand.
                if lit && !lp.label.is_empty() {
                    let g = pg.layout_no_wrap(lp.label.clone(), crate::mono(9.0), pal.text);
                    let br = Rect::from_min_size(r.right_bottom() + vec2(2.0, 2.0), g.size() + vec2(6.0, 2.0));
                    pg.rect_filled(br, CornerRadius::same(2), pal.window);
                    pg.galley(br.min + vec2(3.0, 1.0), g, pal.text);
                }
                if lit && !lp.derived && held.is_none() {
                    let dr = pdel_rect(lp);
                    let d_hot = resp.hover_pos().is_some_and(|q| dr.contains(q));
                    pg.rect_filled(dr, CornerRadius::same(2), if d_hot { pal.warn } else { pal.control });
                    pg.rect_stroke(dr, CornerRadius::same(2), Stroke::new(1.0, if d_hot { pal.warn } else { pal.line }), egui::StrokeKind::Inside);
                    pg.text(dr.center(), egui::Align2::CENTER_CENTER, "x", crate::mono(8.5), if d_hot { pal.on_accent } else { pal.text_dim });
                    self.last_point_dels.push((lp.id, dr));
                }
            }
        }

        // ghost (move/resize preview) + rubber-band overlay
        for (pitch, start, len, color) in &ghost {
            let yt = y_top(*pitch as f32);
            let bar = Rect::from_min_max(pos2(x_of(*start), yt + 1.0), pos2(x_of(*start + *len), yt + rh - 1.0));
            pc.rect_filled(bar, CornerRadius::same(2), color.gamma_multiply(0.5));
            pc.rect_stroke(bar, CornerRadius::same(2), Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
        }
        for (r, color) in &hit_ghost {
            pc.add(egui::Shape::convex_polygon(diamond(*r), color.gamma_multiply(0.5), Stroke::new(1.0, Color32::WHITE)));
        }
        for c in &point_ghost {
            pc.circle_stroke(*c, POINT_R, Stroke::new(1.5, Color32::WHITE));
        }
        // The connection in flight, from the socket it left to the pointer.
        if let Some((id, at)) = self.link_drag {
            if let Some(nb) = note_of(id) {
                let from = link_rect(nb).center();
                // Green where it will land, red where it is over a note that cannot take it, and
                // neutral over open space. A line that lights up and is then refused is worse than
                // one that never lit: it says the drop was good.
                let col = match (link_target(id, at), hit(at).is_some() || notes.iter().any(|n| on_note(n, at))) {
                    (Some(_), _) => pal.ok,
                    (None, true) => pal.warn,
                    (None, false) => pal.accent,
                };
                let lit = col != pal.accent;
                pc.line_segment([from, at], Stroke::new(if lit { 2.0 } else { 1.5 }, col));
                pc.circle_stroke(at, 5.0, Stroke::new(1.5, col));
            }
        }
        if let Some(r) = band {
            pc.rect_filled(r, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(120, 160, 220, 40));
            pc.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, pal.accent), egui::StrokeKind::Inside);
        }
        p.line_segment([pos2(grid.left(), grid.top()), pos2(grid.right(), grid.top())], Stroke::new(1.0, pal.line));
        p.line_segment([pos2(grid.left(), rect.top()), pos2(grid.left(), rect.bottom())], Stroke::new(1.0, pal.line));

        // ================= command lane =================
        // Everything the clip's steps hold, typed by colour and tag rather than split into a lane
        // per opcode: a command behind a tab nobody opened is a command hidden from the composer.
        // The caller's rows say what kind of thing stands where.
        let lg = Rect::from_min_max(lane_rect.min, pos2(grid.left(), lane_rect.bottom())); // gutter: the focused mark's editor
        self.last_gutter = lg;
        self.last_lane = lc;
        p.rect_filled(lc, CornerRadius::ZERO, pal.well);
        p.rect_filled(lg, CornerRadius::ZERO, pal.header);
        p.line_segment([pos2(rect.left(), lane_rect.top()), pos2(rect.right(), lane_rect.top())], Stroke::new(1.0, pal.line));
        let pc_lane = ui.painter_at(lc);
        self.last_rows = (0..n_rows).map(row_rect).collect();
        // What the clips around this one hold, in its rows and dimmed as their notes are, so the
        // clip is read against where the voice's commands, velocities and lane events stand the
        // whole width of the view. Drawn, never taken hold of: each in its slot of its step's column,
        // as the clip's own are.
        let around_chips: Vec<(usize, Rect)> = around.marks.iter().enumerate().filter(|(_, m)| m.row < n_rows).filter_map(|(k, m)| {
            let n = around.marks.iter().filter(|o| o.step == m.step && o.row == m.row).count().max(1);
            let i = around.marks[..k].iter().filter(|o| o.step == m.step && o.row == m.row).count();
            let (x0, x1) = (x_of(m.step as f64), x_of(m.step as f64 + 1.0));
            let w = ((x1 - x0) / n as f32).max(2.0);
            let (mx, half) = (x0 + w * (i as f32 + 0.5), (w * 0.5 - 1.0).max(1.0));
            (mx + half >= lc.left() && mx - half <= lc.right())
                .then(|| (k, Rect::from_min_max(pos2(mx - half, chip_top(m.row)), pos2(mx + half, floor_y(m.row)))))
        }).collect();
        for r in 0..n_rows {
            let rr = row_rect(r);
            pc_lane.line_segment([pos2(lc.left(), floor_y(r)), pos2(lc.right(), floor_y(r))], Stroke::new(1.0, pal.grid));
            if r > 0 {
                pc_lane.line_segment([pos2(lc.left(), rr.top()), pos2(lc.right(), rr.top())], Stroke::new(1.0, pal.line));
            }
            // Its name, where no mark of the row stands over it: drawn under one, it garbles the tag.
            if let Some(name) = self.lane_labels.get(r) {
                let g = pc_lane.layout_no_wrap(name.clone(), crate::prop(8.5), pal.text_dim.gamma_multiply(0.7));
                let at = Rect::from_min_size(pos2(lc.left() + 3.0, rr.top() + 1.0), g.size());
                if !(0..marks.len()).any(|k| marks[k].row == r && mark_rect(k).intersects(at))
                    && !around_chips.iter().any(|&(k, c)| around.marks[k].row == r && c.intersects(at)) {
                    pc_lane.galley(at.min, g, pal.text_dim);
                }
            }
        }
        // Shaded outside the clip, as the grid is above it: its commands are the clip's own.
        for (a, b) in [(lc.left(), x_of(0.0)), (x_of(total_beats), lc.right())] {
            if b > a {
                pc_lane.rect_filled(Rect::from_min_max(pos2(a, lc.top()), pos2(b, lc.bottom())), CornerRadius::ZERO, Color32::from_black_alpha(70));
            }
        }
        for &(k, chip) in &around_chips {
            let m = &around.marks[k];
            let col = m.color.gamma_multiply(0.5);
            pc_lane.rect_filled(chip, CornerRadius::same(2), col.gamma_multiply(0.18));
            if let Some((v, min, max)) = m.scalar {
                let y = chip.bottom() - (v.clamp(min, max) - min) as f32 / (max - min).max(1) as f32 * content_h;
                pc_lane.rect_filled(Rect::from_min_max(pos2(chip.left(), y), chip.right_bottom()), CornerRadius::same(2), col.gamma_multiply(0.5));
                pc_lane.line_segment([pos2(chip.left(), y), pos2(chip.right(), y)], Stroke::new(1.5, col));
            }
            let edge = Stroke::new(1.0, col.gamma_multiply(0.55));
            if m.outside {
                let r = chip.shrink(0.5);
                pc_lane.extend(egui::Shape::dashed_line(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
                                                        edge, 3.0, 2.0));
            } else {
                pc_lane.rect_stroke(chip, CornerRadius::same(2), edge, egui::StrokeKind::Inside);
            }
            if chip.width() + 2.0 >= crate::ts(MARK_NAME_MIN_W) {
                pc_lane.text(pos2(chip.left() + 3.0, chip.top() + 1.0), egui::Align2::LEFT_TOP, &m.tag, crate::mono(9.0), col);
            }
        }
        self.last_around_marks = around_chips;
        if let Some((fs, _)) = self.lane_focus {
            let (x0, x1) = (x_of(fs as f64), x_of(fs as f64 + 1.0));
            pc_lane.rect_filled(Rect::from_min_max(pos2(x0, lc.top()), pos2(x1, lc.bottom())), CornerRadius::ZERO, Color32::from_white_alpha(14));
        }
        let lane_hover = resp.hover_pos().filter(|q| lc.contains(*q));
        let hot = lane_hover.and_then(mark_at);
        // Visible marks, in x order, for the fan-out and for drawing.
        let mut vis: Vec<usize> = Vec::new();
        self.last_marks.clear();
        self.last_fields.clear();
        self.last_dels.clear();
        self.last_names.clear();
        for k in 0..marks.len() {
            let (mx, w) = mark_x(k);
            if mx + w < lc.left() || mx - w > lc.right() {
                continue;
            }
            vis.push(k);
            let m = &marks[k];
            let (top, floor) = (chip_top(m.row), floor_y(m.row));
            self.last_marks.push((
                m.id,
                Rect::from_min_max(pos2(mx - (w * 0.5).max(3.0), row_rect(m.row).top()), pos2(mx + (w * 0.5).max(3.0), floor)),
            ));
            let selected = self.lane_sel.contains(&m.id);
            let lit = hot == Some(k) || selected || self.lane_focus.is_some_and(|(_, id)| id == Some(m.id));
            let col = m.color.gamma_multiply(if lit { 1.0 } else { 0.8 });
            // A mark owns its step -- one to a step of its row, so nothing else can share the
            // column -- and is drawn as a block filling the step rather than as a hairline down
            // the middle of the room it already has.
            let half = (w * 0.5 - 1.0).max(1.0);
            let chip = Rect::from_min_max(pos2(mx - half, top), pos2(mx + half, floor));
            pc_lane.rect_filled(chip, CornerRadius::same(2), col.gamma_multiply(if lit { 0.30 } else { 0.18 }));
            // A value on an axis keeps its height inside the block -- the automation sub-lanes'
            // shape, so one value means one thing in both places -- with the block behind it
            // saying which step it belongs to.
            if let Some((v, min, max)) = m.scalar {
                let f = (v.clamp(min, max) - min) as f32 / (max - min).max(1) as f32;
                let y = floor - f * content_h;
                pc_lane.rect_filled(Rect::from_min_max(pos2(chip.left(), y), pos2(chip.right(), floor)), CornerRadius::same(2), col.gamma_multiply(0.5));
                pc_lane.line_segment([pos2(chip.left(), y), pos2(chip.right(), y)], Stroke::new(2.0, col));
            }
            // Selected, it is outlined white, as a selected note is.
            if selected {
                pc_lane.rect_stroke(chip, CornerRadius::same(2), Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Inside);
            }
            let edge = Stroke::new(1.0, col.gamma_multiply(if lit { 1.0 } else { 0.55 }));
            if m.outside {
                let r = chip.shrink(0.5);
                pc_lane.extend(egui::Shape::dashed_line(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
                                                        edge, 3.0, 2.0));
            } else {
                pc_lane.rect_stroke(chip, CornerRadius::same(2), edge, egui::StrokeKind::Inside);
            }
            if w >= crate::ts(MARK_NAME_MIN_W) {
                pc_lane.text(pos2(chip.left() + 3.0, chip.top() + 1.0), egui::Align2::LEFT_TOP, &m.tag, crate::mono(9.0), col);
            }
            // Take it off its step. Drawn whenever the block holds it, not only under the pointer:
            // the button is there so the way to take a mark off can be seen, and one that shows only
            // under the pointer cannot.
            if let Some(dr) = del_rect(k) {
                let d_hot = lane_hover.is_some_and(|q| dr.contains(q));
                pc_lane.rect_filled(dr, CornerRadius::same(2), if d_hot { pal.warn } else { pal.control });
                pc_lane.rect_stroke(dr, CornerRadius::same(2),
                                    Stroke::new(1.0, if d_hot { pal.warn } else { pal.line }),
                                    egui::StrokeKind::Inside);
                let ink = if d_hot { pal.on_accent } else { pal.text_dim };
                pc_lane.text(dr.center(), egui::Align2::CENTER_CENTER, "x", crate::mono(8.5), ink);
                self.last_dels.push((m.id, dr));
            }
            // The operands, where there is room for them: each its own row, named and draggable,
            // so the number is edited where the thing it belongs to is.
            for i in 0..m.fields.len() {
                let Some(fr) = field_rect(k, i) else { break };
                let f = &m.fields[i];
                let f_hot = self.lane_field.is_some_and(|(id, slot, ..)| id == m.id && slot == i)
                    || lane_hover.is_some_and(|q| fr.contains(q));
                pc_lane.rect_filled(fr, CornerRadius::same(2), if f_hot { pal.control_hover } else { pal.control });
                pc_lane.rect_stroke(fr, CornerRadius::same(2),
                                    Stroke::new(1.0, if f_hot { col } else { pal.line }),
                                    egui::StrokeKind::Inside);
                let vg = pc_lane.layout_no_wrap(f.text(), crate::mono(9.5),
                                                if f_hot { pal.text } else { col });
                let vw = vg.size().x;
                pc_lane.galley(pos2(fr.right() - 3.0 - vw, fr.center().y - vg.size().y * 0.5), vg, pal.text);
                // The name in what is left, cut rather than wrapped: an operand name folding onto
                // a second line would push the row below it off the mark.
                let room = fr.width() - 9.0 - vw;
                if room > 8.0 {
                    let mut job = egui::text::LayoutJob::simple_singleline(
                        f.label.clone(), crate::prop(8.5), pal.text_dim);
                    job.wrap = egui::text::TextWrapping {
                        max_width: room,
                        max_rows: 1,
                        break_anywhere: true,
                        overflow_character: None,
                    };
                    let lg = pc_lane.layout_job(job);
                    pc_lane.galley(pos2(fr.left() + 3.0, fr.center().y - lg.size().y * 0.5), lg, pal.text_dim);
                }
                self.last_fields.push((m.id, i, fr));
            }
            // The name, in the room under the tag and the operand rows: down the block, top to bottom
            // as the pitch lane writes a fixed note, as large as five characters fit its height and no
            // larger than the block is wide, a longer name cut at its foot. It turns across once the
            // text it shows down fits across at that size -- the same text, cut at the right where it
            // was at the foot -- and from there a wider block shows more of it, and then, the whole
            // line of it (five characters' worth at least) in, a larger one: never smaller than down,
            // and no larger than the pitch lane's.
            if !m.name.is_empty() {
                let tag_h = if w >= crate::ts(MARK_NAME_MIN_W) { crate::ts(MARK_TAG_H) } else { 0.0 };
                let rows = (0..m.fields.len()).take_while(|&i| field_rect(k, i).is_some()).count();
                let room = Rect::from_min_max(pos2(chip.left() + 1.0, chip.top() + tag_h + crate::ts(FIELD_H) * rows as f32 + 1.0),
                                              pos2(chip.right() - 1.0, chip.bottom() - 2.0));
                let five = pc_lane.layout_no_wrap("00000".to_owned(), FontId::monospace(10.0), col).size();
                let len = pc_lane.layout_no_wrap(m.name.clone(), FontId::monospace(10.0), col).size().x;
                let down_px = (10.0 * room.height() / five.x).min(10.0 * room.width() / five.y).min(36.0);
                let shown_down = (len * down_px / 10.0).min(room.height());
                let across = room.width() - 2.0 >= shown_down;
                let px = if across {
                    down_px.max((10.0 * room.height() / five.y).min(10.0 * (room.width() - 2.0) / len.max(five.x)).min(36.0))
                } else {
                    down_px
                };
                if px >= 7.0 {
                    let g = pc_lane.layout_no_wrap(m.name.clone(), FontId::monospace(px), col);
                    let clip = pc_lane.with_clip_rect(room.intersect(pc_lane.clip_rect()));
                    let size = g.size();
                    let drawn = if across {
                        let at = pos2(room.left() + 2.0, room.center().y - size.y * 0.5);
                        clip.galley(at, g, col);
                        Rect::from_min_size(at, size)
                    } else {
                        // turned a quarter clockwise about its top-left, the galley's height runs leftwards
                        let at = pos2(room.center().x + size.y * 0.5, room.top());
                        clip.add(egui::epaint::TextShape::new(at, g, col).with_angle(std::f32::consts::FRAC_PI_2));
                        Rect::from_min_max(pos2(at.x - size.y, at.y), pos2(at.x, at.y + size.x))
                    };
                    self.last_names.push((m.id, drawn, across, px));
                }
            }
        }
        if let (Some(r), true) = (band_r, primary_down) {
            pc_lane.rect_filled(r, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(120, 160, 220, 40));
            pc_lane.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, pal.accent), egui::StrokeKind::Inside);
        }
        // Crowded marks fan out into a row above the lane. A mark whose own slot is already wide
        // enough to aim at is not a candidate at all, so zoomed in there is nothing to fan and the
        // row never appears; zoomed out every mark qualifies and the distance rules group them.
        let fan_entries: Vec<FanEntry<'_>> = vis
            .iter()
            .filter(|&&k| mark_x(k).1 < MARK_AIMABLE_PX)
            .map(|&k| FanEntry { x: mark_x(k).0, id: marks[k].id, color: marks[k].color, tag: &marks[k].tag })
            .collect();
        let cfg = FanCfg { pitch: 14.0, gap: MARK_AIMABLE_PX, ..FanCfg::default() };
        let fan = self.lane_fan.show(ui, pal, &fan_entries, lc, (lc.top() - 18.0, lc.top() - 2.0), cfg);
        self.last_fan = fan.row;
        let fan_idx: Vec<usize> = vis.iter().copied().filter(|&k| mark_x(k).1 < MARK_AIMABLE_PX).collect();
        let picked = fan.picked.map(|i| fan_idx[i]).or(hot);
        // What the mark under the pointer says, in full. Above the lane when no row is open,
        // above the row when one is -- a callout the row then covers is a callout nobody reads.
        self.last_callout = None;
        if let Some(k) = picked {
            let m = &marks[k];
            let text = if m.detail.is_empty() { m.tag.clone() } else { format!("{}  {}", m.tag, m.detail) };
            self.last_callout = Some((m.id, text.clone()));
            let font = crate::mono(10.0);
            let g = ui.painter().layout_no_wrap(text.clone(), font.clone(), pal.text);
            let top = if fan.row.is_some() { lc.top() - 22.0 - g.size().y } else { lc.top() - 4.0 - g.size().y };
            let x = (mark_x(k).0 - g.size().x * 0.5).clamp(lc.left(), (lc.right() - g.size().x - 6.0).max(lc.left()));
            let box_r = Rect::from_min_size(pos2(x, top), g.size() + vec2(6.0, 4.0));
            let pc_call = ui.painter_at(rect);
            pc_call.rect_filled(box_r, CornerRadius::same(3), pal.window);
            pc_call.rect_stroke(box_r, CornerRadius::same(3), Stroke::new(1.0, m.color.gamma_multiply(0.7)), egui::StrokeKind::Inside);
            pc_call.galley(box_r.min + vec2(3.0, 2.0), g, pal.text);
        }
        // playback progress line, full height (grid + lanes)
        if let Some(ph) = playhead {
            let x = x_of(ph);
            pc.line_segment([pos2(x, rect.top()), pos2(x, grid.bottom())], Stroke::new(1.5, pal.playhead));
            pc_lane.line_segment([pos2(x, lc.top()), pos2(x, lc.bottom())], Stroke::new(1.5, pal.playhead));
        }

        edits
    }
}

