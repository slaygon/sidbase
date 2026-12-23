//! Cubase-style arrangement timeline: horizontal tracks, clips as rounded
//! blocks you drag to move and edge-drag to resize, a beat/bar ruler, snap
//! grid and a playhead.
//!
//! Immediate-mode contract: the caller owns the clip data. `LaneView::show`
//! draws the current `clips`, handles pointer interaction, and returns the
//! edits the user made this frame as a `Vec<TimelineEdit>`. Apply them to your
//! model and pass the updated slice next frame. `LaneView` itself only holds
//! *view* state (zoom, scroll, in-flight drag) -- never the song.

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
};

use crate::theme::Palette;
use crate::util::lerp_col;

/// One clip on the timeline. Positions are in beats.
#[derive(Clone, Debug)]
pub struct Clip {
    pub id: u64,
    pub lane: usize,
    pub start: f64,
    pub len: f64,
    pub name: String,
    pub color: Color32,
    /// Clips sharing a group come from the same source material; hovering one highlights
    /// the whole group. Give a clip its own `id` here when it shares with nothing.
    pub group: u64,
    /// A clip still being made -- a recording, growing as it is played: drawn over the other
    /// clips, and never hit, picked or dragged, since it is not the caller's to edit yet.
    pub live: bool,
}

/// One horizontal track (row). Drawn in the left header column: `name` top-left,
/// Mute/Solo buttons bottom-left, a level meter down the right edge. `level`/`peak`
/// are normalised 0..1 (the caller maps audio into that range); `muted`/`soloed`
/// are the button states the caller owns and toggles from the returned edits.
#[derive(Clone, Debug, Default)]
pub struct Track {
    pub name: String,
    pub muted: bool,
    pub soloed: bool,
    pub level: f32,
    pub peak: f32,
    /// Armed for keyboard play-along; drawn as a green bar down the row's left edge.
    pub armed: bool,
    /// Armed for recording: the header's "R" button, left of Mute -- filled in the warning red
    /// while set. What arming means is the caller's; the widget only draws it and reports the click
    /// (`TimelineEdit::ToggleRecord`) and the right-click (`RecordMenu`).
    pub rec_armed: bool,
    /// The header's "L" button, left of record (beside the stack in the compact header): filled
    /// in the accent colour while set. The caller's meaning, as `rec_armed` is; the widget draws
    /// it and reports the click (`TimelineEdit::ToggleLegato`) and the right-click (`LegatoMenu`).
    pub legato: bool,
    /// A fifth button left of "L", labelled by the caller and lit while its bool is set: the
    /// caller's meaning, as `legato` is. Drawn in the full header only, and only where the row has
    /// room for it; the widget reports the click (`TimelineEdit::ToggleExtra`) and the right-click
    /// (`ExtraMenu`).
    pub extra: Option<(String, bool)>,
    /// This voice currently owns the global filter (drives the cutoff register); drawn as a
    /// small "FLV" tag in the header. Domain-neutral flag -- the caller decides what it means.
    pub filter: bool,
    /// This voice's signal passes through the shared filter right now (on the SID, its bit of
    /// the routing register). Drawn as a small outlined low-pass glyph in its own slot left of
    /// the "FLV" tag (above it in the compact header), so the marks line up down the column.
    /// Separate from `filter`: the voice that drives the filter and the voices it filters are
    /// different questions.
    pub routed: bool,
    /// Which passbands the filter has open while `routed`: low = 1, band = 2, high = 4, any
    /// combination (low + high is a notch). The glyph draws the combined response -- the open
    /// bands' outputs sum, so each point takes the loudest of them -- and 0 draws a flat line in
    /// the warning colour: routed through a filter with no band open, nothing passes.
    pub bands: u8,
    /// A sub-lane of the row above it: the header indents, drops its meter and its buttons, and
    /// draws its name small. Cubase's automation lanes are the shape this exists for -- a lane
    /// that belongs to the track above rather than standing beside it. Domain-neutral, as
    /// `filter` is: the caller decides what hangs off which.
    pub sub: bool,
    /// Row height in pixels, or `None` for the view's shared `lane_height`. Absolute, so it does
    /// not follow the ctrl+shift row zoom: a row that exists to be a few pixels of marker strip
    /// stays that whatever the voice rows are doing. Scale it caller-side if you want otherwise.
    pub height: Option<f32>,
    /// Draws a disclosure chevron in the header (`Some(true)` = closed) and emits
    /// `ToggleCollapse` when it is clicked. `None` = no chevron.
    pub collapsed: Option<bool>,
    /// Draws a "+" at the right of the header, emitting `AddLane`. Dropped when the row is too
    /// short to fit it, like the M/S buttons.
    pub add_button: bool,
    /// Draws a "-" in the "+"'s place, emitting `RemoveLane`: for a child row, whose "+" is its
    /// parent's. A row with both draws the "+".
    pub remove_button: bool,
    /// This row's body handles its own content: no clip is drawn, moved, resized or created on
    /// it, and pointer gestures inside it come back as `LanePoint` for the caller to interpret.
    /// Only the caller knows what a row like that carries, so only the caller can hit-test it.
    pub body_owned: bool,
    /// The bottom edge of this row's header is a vertical grab strip: dragging it emits
    /// `ResizeLane` with the frame's delta, and the caller owns the height it applies. Only the
    /// header edge, not the body's -- the body is where a breakpoint is dragged, and a grab
    /// strip across it would swallow every event drawn in the last few pixels of the row.
    pub resizable: bool,
    /// This row is in a state the caller needs the composer to see and act on. The header drops
    /// everything it would otherwise draw -- name, tags, meter, buttons, focus and arm marks --
    /// fills in the warning colour and draws `(0)` large with `(1)` as a small button under it,
    /// which emits `TimelineEdit::Alarm`. Domain-neutral like `filter`: the widget knows nothing
    /// about what is wrong or what clearing it does, and a row is either alarmed or normal --
    /// there is no half state, because a header showing both would be the thing it replaces.
    pub alarm: Option<(String, String)>,
    /// Short marks after the name on the header's first line, in order, for a few of the row's
    /// settings at a glance. Those the line has no room for before the filter marks are not
    /// drawn, nor any after them, and the compact header draws none.
    pub tags: Vec<HeaderTag>,
}

/// A mark in a track header (`Track::tags`): its text, in a small box when `boxed`, and in the
/// dimmed text colour when `dim`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeaderTag {
    pub text: String,
    pub boxed: bool,
    pub dim: bool,
}

impl Track {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Default::default() }
    }
}

/// An edit the user performed this frame. Live during a drag (emitted every
/// frame) so the caller can reflect the motion immediately.
#[derive(Clone, Copy, Debug)]
pub enum TimelineEdit {
    /// Replace the selection with this clip, or clear it.
    Select(Option<u64>),
    /// Shift+click on a clip: take it into the selection, or out of it.
    SelectToggle(u64),
    /// A Shift+drag band was let go over this clip: add it to the selection. One per clip.
    SelectAdd(u64),
    /// A move drag of `id`, and with it every other selected clip. `clone` is set while Alt is
    /// held, `copy` while Alt+Shift is: either way the caller should leave the originals in place
    /// and drop new clips at the moved positions on release -- what the two new ones are is the
    /// caller's (here, sharing the source material or not).
    Move { id: u64, lane: usize, start: f64, clone: bool, copy: bool },
    Resize { id: u64, start: f64, len: f64 },
    /// Ctrl/Cmd+click on a clip at this beat (e.g. to split there). `at` is snapped.
    CtrlClick { id: u64, at: f64 },
    /// A click in a track row -- on a clip or on empty space, Shift or not -- at this snapped
    /// beat: the place a paste goes. Not the second click of a double-click on empty space, which
    /// makes a clip there instead.
    PasteHere { lane: usize, at: f64 },
    /// Double click on empty lane space; create a new empty clip there. `at` is snapped.
    NewClip { lane: usize, at: f64 },
    /// Double click on an existing clip; open it (e.g. in a note/piano-roll editor).
    OpenClip(u64),
    /// User scrubbed the ruler; move the playhead to this beat.
    SetPlayhead(f64),
    /// Double click on the ruler outside the loop band and its markers; start playback from
    /// this beat (snapped). The presses before it have already scrubbed there.
    PlayFrom(f64),
    /// Clicked a track header's Mute button; toggle that lane's mute.
    ToggleMute(usize),
    /// Clicked a track header's Solo button; toggle that lane's solo.
    ToggleSolo(usize),
    /// Clicked a track header's record button; toggle that lane's record arm.
    ToggleRecord(usize),
    /// Clicked a track header's "L" button; toggle that lane's `legato`.
    ToggleLegato(usize),
    /// Right-clicked a track header's "L" button. What it offers is the caller's, at the pointer.
    LegatoMenu(usize),
    /// Right-clicked a track header's record button, likewise.
    RecordMenu(usize),
    /// Clicked a track header's fifth button (`Track::extra`).
    ToggleExtra(usize),
    /// Right-clicked it, likewise.
    ExtraMenu(usize),
    /// Right-clicked a track header anywhere but on a button: the row's own menu, likewise.
    HeaderMenu(usize),
    /// Right-clicked a header tag (`Track::tags`): the row and the tag's index, the tag's own menu
    /// or the row's, as the caller has them.
    TagMenu { row: usize, tag: usize },
    /// Right-clicked a clip: what its menu offers is the caller's, at the pointer. `at` is the
    /// beat snapped as a click snaps it, `split` as a Ctrl+click's split does.
    ClipMenu { id: u64, at: f64, split: f64 },
    /// Right-clicked empty space in a track row, likewise: the row and the beat, snapped as a click
    /// snaps it.
    LaneMenu { lane: usize, at: f64 },
    /// Clicked the empty body of a track header (not a M/S button); focus that lane
    /// (e.g. as the target of a play-along arm toggle).
    HeaderClick(usize),
    /// Dragged a loop-range handle on the ruler; both edges (snapped) in beats.
    /// Dragged a loop marker; all three points (start, loop-back, end) in beats. The intro
    /// start..repeat plays once, then repeat..end loops.
    SetLoop { start: f64, repeat: f64, end: f64 },
    /// Clicked the loop band between the handles; toggle the loop engaged/disengaged.
    ToggleLoop,
    /// A Shift+drag over the strip above the ruler, or over the ruler: the range drawn in that strip
    /// (what it means is the caller's -- where a take records, say), both ends snapped, in beats.
    /// Live during the drag. Pressed on one of its ends, the drag moves that end; a plain drag on its
    /// bar slides it, its length kept.
    SetRange { start: f64, end: f64 },
    /// A Shift+click on that range: take it off.
    ClearRange,
    /// Right-clicked the ruler, `at` the beat there snapped as a loop marker's drag snaps it. What
    /// it offers is the caller's, at the pointer.
    RulerMenu { at: f64 },
    /// Clicked a track header's disclosure chevron; expand or collapse that row's children.
    ToggleCollapse(usize),
    /// Clicked a track header's "+"; add a child row under this one.
    AddLane(usize),
    /// Clicked a track header's "-" (`Track::remove_button`); take this row away.
    RemoveLane(usize),
    /// A pointer gesture inside a `body_owned` row. `at` is the snapped beat, `frac` is 0..1
    /// down the row. The caller decides what it means -- grabbing a breakpoint, adding an event
    /// -- because the widget does not know what the row draws. `row_h` is that row's height in
    /// pixels: `frac` alone cannot say how far the pointer is from a value in pixels, and a
    /// grab radius that is not in pixels changes size with the row. `raw` is the pointer's beat
    /// before the snap: `at` rounds to the nearest line, which cannot say which side of a step the
    /// pointer is on, and a row that draws a thing across its step's width has to know.
    LanePoint { lane: usize, at: f64, raw: f64, frac: f32, row_h: f32, kind: PointKind },
    /// A selection band was let go over the beats `from` to `to` and the rows `lanes`, its first
    /// and its last. The clips it touched are reported as `SelectAdd`; what a `body_owned` row
    /// draws there is the caller's to take.
    Band { from: f64, to: f64, lanes: (usize, usize) },
    /// Dragging the bottom edge of a `resizable` row's header. `delta` is this frame's vertical
    /// motion in pixels; the caller owns the height and applies it.
    ResizeLane { lane: usize, delta: f32 },
    /// Clicked the button under an alarmed row's message; the caller clears whatever it means.
    Alarm(usize),
}

/// The time axis as `show` resolved it this frame, handed to `lane_body` so a row that paints
/// its own content can place things at beats. The clip path never needs this -- a clip's rect is
/// computed for it -- but a row drawing loose events does.
#[derive(Clone, Copy, Debug)]
pub struct LaneTime {
    pub origin_x: f32,
    pub scroll_beats: f64,
    pub px_per_beat: f32,
}

impl LaneTime {
    pub fn x(&self, beat: f64) -> f32 {
        self.origin_x + ((beat - self.scroll_beats) as f32) * self.px_per_beat
    }
    pub fn beat(&self, x: f32) -> f64 {
        self.scroll_beats + (x - self.origin_x) as f64 / self.px_per_beat as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointKind {
    Press,
    /// Held and moving. Emitted every frame, so apply it live and commit on `Release`.
    Drag,
    Release,
    Double,
    Right,
}

#[derive(Clone, Copy)]
enum DragMode {
    Move,
    ResizeL,
    ResizeR,
}

// A ruler loop-range grab: an edge handle, or the band itself (carrying the grab offset in beats so
// the whole range slides under the pointer). The timeline's ruler and the piano roll's share it.
#[derive(Clone, Copy)]
pub(crate) enum LoopGrab {
    Start,
    Repeat,
    End,
    Band(f64),
}

// How far either side of a loop point a press takes hold of it.
pub(crate) const LOOP_GRAB: f32 = 6.0;

impl LoopGrab {
    // Whether `x` is within reach of one of the three points, drawn at `xs` (start, loop-back, end).
    pub(crate) fn near(x: f32, (lhx, mhx, rhx): (f32, f32, f32)) -> bool {
        (x - lhx).abs() <= LOOP_GRAB || (x - mhx).abs() <= LOOP_GRAB || (x - rhx).abs() <= LOOP_GRAB
    }

    // Whether `x` is on the band between the start and the end, clear of their reach.
    pub(crate) fn in_band(x: f32, (lhx, _, rhx): (f32, f32, f32)) -> bool {
        x > lhx + LOOP_GRAB && x < rhx - LOOP_GRAB
    }

    // What a press at `x` takes hold of: the nearest point within reach -- the loop-back point on a
    // tie, so a coincident start/loop-back grabs the loop-back and pulling it right opens an intro --
    // else the band, `off` beats from the start to where it was pressed.
    pub(crate) fn at(x: f32, xs: (f32, f32, f32), off: f64) -> Option<LoopGrab> {
        let (lhx, mhx, rhx) = xs;
        let cands = [(LoopGrab::Repeat, (x - mhx).abs()), (LoopGrab::Start, (x - lhx).abs()), (LoopGrab::End, (x - rhx).abs())];
        cands.into_iter().filter(|&(_, d)| d <= LOOP_GRAB).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(g, _)| g)
            .or_else(|| Self::in_band(x, xs).then_some(LoopGrab::Band(off)))
    }

    // The three points with this grab dragged to `beat`, `snap` putting a beat on the grid.
    pub(crate) fn points(self, (ls, lr, le): (f64, f64, f64), beat: f64, snap: impl Fn(f64) -> f64) -> (f64, f64, f64) {
        let cur = snap(beat).max(0.0);
        match self {
            LoopGrab::Start => (cur.min(lr), lr, le),
            // loop-back is free in [0, end), stopping a beat short of the end -- a loop with nothing
            // between the two has nothing to play round, so a player plays on past it -- and if it
            // crosses below start, pull start down with it.
            LoopGrab::Repeat => { let m = cur.min((le - 1.0).max(0.0)); (ls.min(m), m, le) }
            // the end is free past the first beat, and dragged onto loop-back or before it, takes
            // loop-back to the beat before it, for the same reason -- and start with it
            LoopGrab::End => {
                let e = cur.max(1.0);
                let m = lr.min(e - 1.0);
                (ls.min(m), m, e)
            }
            LoopGrab::Band(off) => {
                let ns = snap(beat - off).max(0.0);
                let d = ns - ls;
                (ns, lr + d, le + d)
            }
        }
    }
}

// A press on the loop, held: what it took hold of and where it landed. It sets no point until the
// pointer has gone past a click, so a click on the band moves the playhead alone -- the band's snap
// would otherwise move a loop whose points the grid does not hold -- and then only a point that
// moves, so a press that moves none reports nothing for a caller to record.
#[derive(Clone, Copy)]
pub(crate) struct LoopHold {
    pub(crate) grab: LoopGrab,
    from: Pos2,
    dragged: bool,
}

impl LoopHold {
    pub(crate) fn new(grab: LoopGrab, from: Pos2) -> Self {
        LoopHold { grab, from, dragged: false }
    }

    // The points the pointer at `p`, over `beat`, sets: None while it sets none.
    pub(crate) fn drag_to(&mut self, p: Pos2, click_dist: f32, pts: (f64, f64, f64), beat: f64, snap: impl Fn(f64) -> f64) -> Option<(f64, f64, f64)> {
        self.dragged |= p.distance(self.from) > click_dist;
        let new = self.grab.points(pts, beat, snap);
        (self.dragged && new != pts).then_some(new)
    }
}

// A press on the range: what it holds, where it landed, and whether it has moved past a click -- a
// Shift+click on the range takes it off, a plain click on its bar moves the playhead.
#[derive(Clone, Copy)]
struct RangeGrab {
    hold: RangeHold,
    from: Pos2,
    dragged: bool,
}

#[derive(Clone, Copy)]
enum RangeHold {
    // a Shift press: the end that stays where it is (the one not pressed on, or where a new range began)
    End(f64),
    // a plain press on its bar, which slides it: where it landed, in beats from the range's start
    Slide(f64),
}

#[derive(Clone)]
struct Drag {
    id: u64,
    mode: DragMode,
    /// beats between the pointer and the clip start at grab time (Move only)
    grab: f64,
    /// Every clip the move carries, as (start, lane, len) at grab time, so an Alt-clone or copy
    /// can draw a ghost of where each original stays (Move only).
    group: Vec<(f64, usize, f64)>,
}

/// Persistent view + interaction state for one timeline. Keep one per editor.
pub struct LaneView {
    pub px_per_beat: f32,
    pub scroll_beats: f64,
    pub lane_height: f32,
    /// The most the wheel zooms a row to, in pixels: a caller that knows the room its rows have sets
    /// the height that fills it. None, `LANE_H_MAX` at the text scale.
    pub lane_h_max: Option<f32>,
    pub beats_per_bar: u32,
    /// The grid's middle level, in beats: a line every `group` beats, drawn between the beat lines
    /// and the bar lines and standing once single beats are thinned away -- a caller's own beat of
    /// several of these (a quarter note of four steps, say). It should divide `beats_per_bar`; 1, none.
    pub group: u32,
    /// Snap granularity in beats; 0 disables snapping.
    pub snap: f64,
    /// The track-header column's width. Narrower than about 100 px (text-scaled) the headers lay
    /// out compact, for a small window: see `HEADER_W_COMPACT`.
    pub header_w: f32,
    /// Width of a reserved column down the right edge of the lane rows, mirroring
    /// `header_w` on the left: the lanes, clips and grid stop at its left edge while
    /// the ruler still spans the full width. The widget draws nothing in it -- the
    /// caller paints the per-lane cells from `tail_rects` on top. 0 = no column.
    pub tail_w: f32,
    pub ruler_h: f32,
    /// The strip above the ruler: the playhead's arrow at its foot, `MARKER_H` tall, and `show`'s
    /// range drawn across it. A caller with room above the timeline gives the strip that room.
    pub gutter_h: f32,
    /// The height of a scroll bar along the foot of the lane rows, its thumb the part of the
    /// clips' span in view: dragged, it scrolls, and an end of it dragged zooms, the other end
    /// staying put; pressed beside the thumb, the view centres there and drags on from it. The rows
    /// end above it. 0 = none.
    pub hbar_h: f32,
    /// Text drawn in the top-left corner cell above the track-header column
    /// (e.g. "Voices"). Empty = nothing.
    pub corner_label: String,
    /// Groups lit from outside, as hovering one of its clips lights a group: a list's picks, say.
    pub lit_groups: Vec<u64>,
    /// The modifier keys its mouse gestures take.
    pub mods: crate::LaneMods,
    drag: Option<Drag>,
    /// A Shift+drag selection band, from where it was pressed.
    band: Option<Pos2>,
    mid_pan: bool,
    scrub: bool,
    /// A loop-range grab in progress (edge handle or the band being slid).
    loop_drag: Option<LoopHold>,
    /// A Shift press on the strip above the ruler or on the ruler, held: the range's gesture.
    range_grab: Option<RangeGrab>,
    /// A Ctrl+drag on the ruler, from the beat it was pressed at: let go, the view zooms to it.
    zoom_drag: Option<f64>,
    /// The scroll bar's thumb held, or an end of it.
    hbar_grab: Option<HbarGrab>,
    /// The scroll bar and its thumb as last drawn.
    last_hbar: Option<(Rect, Rect)>,
    /// The `body_owned` row a press landed in and where it landed, held until the button comes
    /// back up so a drag that leaves the row keeps reporting to the row it started in. The
    /// position is what separates a click from a drag: without it every press would emit a Drag
    /// on its own frame, so merely clicking a value would write one.
    lane_grab: Option<(usize, Pos2)>,
    /// The `resizable` row whose header edge a press landed on, held until the button comes back
    /// up. Latched for the same reason `lane_grab` is: a resize drag leaves the strip almost at
    /// once, and an un-latched one would stop the moment it did.
    hdr_resize: Option<usize>,
    /// The header tags the last `show` drew: the row and the tag's rect, in order.
    tags_drawn: Vec<(usize, Rect)>,
}

impl Default for LaneView {
    fn default() -> Self {
        Self {
            px_per_beat: 24.0,
            scroll_beats: 0.0,
            lane_height: 56.0,
            lane_h_max: None,
            beats_per_bar: 4,
            group: 1,
            snap: 1.0,
            header_w: 130.0,
            tail_w: 0.0,
            ruler_h: 22.0,
            gutter_h: MARKER_H,
            hbar_h: 0.0,
            corner_label: String::new(),
            lit_groups: Vec::new(),
            mods: crate::LaneMods::default(),
            drag: None,
            band: None,
            mid_pan: false,
            scrub: false,
            loop_drag: None,
            range_grab: None,
            zoom_drag: None,
            hbar_grab: None,
            last_hbar: None,
            lane_grab: None,
            hdr_resize: None,
            tags_drawn: Vec::new(),
        }
    }
}

const EDGE_GRAB_PX: f32 = 8.0;
// Half-width of the header's bottom-edge resize strip. Narrower than EDGE_GRAB_PX because a
// collapsed automation row can be 10px tall (SIDbase's are): at 8 the strips of two stacked rows
// would overlap and the upper one would be unreachable.
const RESIZE_GRAB_PX: f32 = 3.0;
// Track-header furniture: a level meter down the right edge, Mute/Solo buttons
// bottom-left. Buttons are dropped when the lane is too short to fit them below
// the name (zoomed-down rows), so they never collide with the label.
const METER_W: f32 = 8.0;
const METER_MARGIN: f32 = 5.0;
const HBTN_W: f32 = 20.0;
const HBTN_H: f32 = 15.0;
const HBTN_GAP: f32 = 4.0;
const MIN_HDR_H_FOR_BTNS: f32 = 42.0;
// A collapsed automation strip is a few pixels tall, so the header furniture has two more
// thresholds below the M/S one: the "+" needs room for a 14px square, and the name/elbow layout
// switches from top-pinned to centred once the row is shorter than one line plus its padding.
const CHEV_W: f32 = 12.0;
const ADD_W: f32 = 14.0;
const MIN_HDR_H_FOR_ADD: f32 = 18.0;
const MIN_HDR_H_FOR_TOP_NAME: f32 = 24.0;
// The compact header, for a small window: the buttons stacked down the left, the filter marks in
// a column beside them, a slim meter, and no name on a main row. A header column narrower than
// COMPACT_HDR_BELOW gets it -- the regular layout's row of four buttons, tags and name need about
// that -- and HEADER_W_COMPACT is the width it is drawn for; both are text-scaled like `header_w`.
pub const HEADER_W_COMPACT: f32 = 63.0;
const COMPACT_HDR_BELOW: f32 = 120.0;
const CMETER_W: f32 = 4.0;
const CTAG_W: f32 = 18.0;
const CBTN_GAP: f32 = 1.5;
const CBTN_PAD: f32 = 3.0;
// The stack shrinks with a row fitted to a short window rather than dropping its buttons at
// once; at this height it gives up, which at 1x is the regular layout's MIN_HDR_H_FOR_BTNS.
const CBTN_H_MIN: f32 = 11.0;

struct HeaderLayout {
    legato: Rect,
    /// The fifth button's place left of "L", and whether the row has room for it there.
    extra: Rect,
    show_extra: bool,
    rec: Rect,
    mute: Rect,
    solo: Rect,
    meter: Rect,
    /// The "FLV" tag and the routed pass-band glyph.
    flv: Rect,
    band: Rect,
    chevron: Rect,
    add: Rect,
    show_btns: bool,
    show_add: bool,
    /// Tall enough to pin the name to the top and draw the sub-lane elbow under it.
    roomy: bool,
    /// The compact layout: a main row draws no name, since the button stack stands where it was.
    compact: bool,
}

// Fixed placement of the meter + M/S buttons inside a track-header rect, so the
// paint and the click hit-test agree. Everything that holds or sits beside a line of text grows
// with the text scale; the meter does not.
fn header_layout(hdr: Rect) -> HeaderLayout {
    let ts = crate::text_scale();
    let compact = hdr.width() < COMPACT_HDR_BELOW * ts;
    let (bw, bh) = (HBTN_W * ts, HBTN_H * ts);
    let (fw, fh) = (crate::ts(if compact { CTAG_W } else { 26.0 }), crate::ts(13.0));
    let meter = Rect::from_min_max(
        Pos2::new(hdr.right() - METER_MARGIN - if compact { CMETER_W } else { METER_W }, hdr.top() + METER_MARGIN),
        Pos2::new(hdr.right() - METER_MARGIN, hdr.bottom() - METER_MARGIN),
    );
    let (legato, rec, mute, solo, flv, band, show_btns, extra);
    if compact {
        let bh = ((hdr.height() - 2.0 * CBTN_PAD - 2.0 * CBTN_GAP) / 3.0).min(bh);
        let y0 = hdr.center().y - (3.0 * bh + 2.0 * CBTN_GAP) * 0.5;
        let at = |k: f32| Rect::from_min_size(Pos2::new(hdr.left() + 8.0, y0 + k * (bh + CBTN_GAP)), egui::vec2(bw, bh));
        (rec, mute, solo) = (at(0.0), at(1.0), at(2.0));
        show_btns = bh >= CBTN_H_MIN * ts;
        // Level with the record and solo buttons; with no stack drawn, side by side on the row.
        let col_x = rec.right() + HBTN_GAP + fw * 0.5;
        let (band_c, flv_c) = if show_btns {
            (Pos2::new(col_x, rec.center().y), Pos2::new(col_x, solo.center().y))
        } else {
            (Pos2::new(rec.center().x, hdr.center().y), Pos2::new(col_x, hdr.center().y))
        };
        band = Rect::from_center_size(band_c, egui::vec2(18.0, 13.0));
        flv = Rect::from_center_size(flv_c, egui::vec2(fw, fh));
        // The column's middle slot, level with mute: a fourth button in the stack would need a
        // taller row than the stack gives up at.
        legato = Rect::from_center_size(Pos2::new(col_x, mute.center().y), egui::vec2(fw, bh));
        extra = Rect::NOTHING;
    } else {
        // Right-align the M/S pair against the meter's left edge (bottom-right of the header).
        let by = hdr.bottom() - 5.0 - bh;
        solo = Rect::from_min_size(Pos2::new(meter.left() - HBTN_GAP - bw, by), egui::vec2(bw, bh));
        mute = Rect::from_min_size(Pos2::new(solo.left() - HBTN_GAP - bw, by), egui::vec2(bw, bh));
        rec = Rect::from_min_size(Pos2::new(mute.left() - HBTN_GAP - bw, by), egui::vec2(bw, bh));
        legato = Rect::from_min_size(Pos2::new(rec.left() - HBTN_GAP - bw, by), egui::vec2(bw, bh));
        extra = Rect::from_min_size(Pos2::new(legato.left() - HBTN_GAP - bw, by), egui::vec2(bw, bh));
        show_btns = hdr.height() >= MIN_HDR_H_FOR_BTNS * ts;
        // Top-right, left of the meter; the glyph's slot is fixed whether or not the row has FLV.
        flv = Rect::from_min_size(Pos2::new(meter.left() - 6.0 - fw, hdr.top() + 5.0), egui::vec2(fw, fh));
        band = Rect::from_min_size(Pos2::new(flv.left() - 4.0 - 18.0, hdr.top() + 5.0), egui::vec2(18.0, 13.0));
    }
    // Chevron and "+" sit on the row's first line, which on a short row is the row -- so both
    // are centred on min(top + 9, centre) rather than pinned to the top.
    let cy = hdr.top() + (hdr.height() * 0.5).min(9.0 * ts);
    let (cw, aw) = (CHEV_W * ts, ADD_W * ts);
    let chevron = Rect::from_min_size(Pos2::new(hdr.left() + 6.0, cy - cw * 0.5), egui::vec2(cw, cw));
    let add = Rect::from_min_size(Pos2::new(hdr.right() - 6.0 - aw, cy - aw * 0.5), egui::vec2(aw, aw));
    HeaderLayout {
        legato,
        // clear of the play-along bar down the row's left edge
        show_extra: !compact && extra.left() >= hdr.left() + 6.0,
        extra,
        rec,
        mute,
        solo,
        meter,
        flv,
        band,
        chevron,
        add,
        show_btns,
        show_add: hdr.height() >= MIN_HDR_H_FOR_ADD * ts,
        roomy: hdr.height() >= MIN_HDR_H_FOR_TOP_NAME * ts,
        compact,
    }
}

// Header tags left to right from `x0`, each `h` tall on the line centred at `cy`, as wide as given
// and `gap` apart. One that would run past `limit` is left out, and every tag after it, so a tag
// never stands where another was meant to be.
fn place_tags(x0: f32, limit: f32, cy: f32, widths: &[f32], h: f32, gap: f32) -> Vec<Rect> {
    let mut x = x0;
    let mut out = Vec::new();
    for &w in widths {
        if x + w > limit {
            break;
        }
        out.push(Rect::from_min_size(Pos2::new(x, cy - h * 0.5), egui::vec2(w, h)));
        x += w + gap;
    }
    out
}

// A header's tags after its name, level with it, up to `limit`; where each was drawn.
fn paint_tags(p: &egui::Painter, tags: &[HeaderTag], name: Rect, limit: f32, pal: &Palette) -> Vec<Rect> {
    let (h, gap, pad) = (crate::ts(15.0), crate::ts(4.0), crate::ts(6.0));
    let galleys: Vec<_> = tags
        .iter()
        .map(|g| p.layout_no_wrap(g.text.clone(), crate::mono(if g.boxed { 10.0 } else { 11.0 }),
                                  if g.dim { pal.text_dim } else { pal.text }))
        .collect();
    let widths: Vec<f32> = tags.iter().zip(&galleys)
        .map(|(g, gl)| if g.boxed { (gl.size().x + pad).max(h) } else { gl.size().x })
        .collect();
    let rects = place_tags(name.right() + gap * 1.5, limit, name.center().y, &widths, h, gap);
    for ((g, gl), r) in tags.iter().zip(galleys).zip(&rects) {
        if g.boxed {
            p.rect(*r, CornerRadius::same(3), pal.control, Stroke::new(1.0, pal.text_dim), StrokeKind::Inside);
        }
        p.galley(r.center() - gl.size() * 0.5, gl, pal.text);
    }
    rects
}

// An alarmed header's two rects: the message, and the button that clears it. The button sits on
// the same bottom line as the M/S pair it replaces, so the column does not move when a row alarms,
// and the message takes whatever is left above it.
fn alarm_layout(hdr: Rect) -> (Rect, Rect) {
    let btn = Rect::from_min_max(
        Pos2::new(hdr.left() + 6.0, hdr.bottom() - 5.0 - crate::ts(HBTN_H)),
        Pos2::new(hdr.right() - 6.0, hdr.bottom() - 5.0),
    );
    (Rect::from_min_max(hdr.left_top(), Pos2::new(hdr.right(), btn.top())), btn)
}

// A disclosure triangle: pointing right when closed, down when open. Same idiom as
// `Container::collapsible`'s, drawn here because a track header has no Ui to put one in.
/// A filter's pass band as a small outlined tag: the response the open `bands` give (low = 1,
/// band = 2, high = 4, any combination -- low + high is a notch), each point the loudest open band,
/// or a flat line in the warning colour when none is open and nothing passes. The track header's
/// "passes through the filter" mark, and a filter curve's mode where it changes.
pub fn band_glyph(p: &egui::Painter, tag: Rect, bands: u8, pal: &Palette) {
    p.rect_stroke(tag, CornerRadius::same(3), Stroke::new(1.0, pal.accent), StrokeKind::Inside);
    let (l, tp, b) = (tag.left(), tag.top(), tag.bottom());
    let (x0, x1, hi, lo) = (l + 3.5, tag.right() - 3.5, tp + 4.5, b - 3.0);
    // Each band's pass level (0 stop, 1 half, 2 pass) at five points across the spectrum; the drawn
    // response is the loudest open band at each point.
    const SHAPE: [[u8; 5]; 3] = [[2, 2, 1, 0, 0], [0, 1, 2, 1, 0], [0, 0, 1, 2, 2]];
    let lvl = |k: usize| (0..3).filter(|&n| bands & (1 << n) != 0).map(|n| SHAPE[n][k]).max();
    let col = if bands & 7 == 0 { pal.warn } else { pal.accent };
    let pts: Vec<Pos2> = (0..5).map(|k| {
        let y = match lvl(k).unwrap_or(0) { 2 => hi, 1 => (hi + lo) * 0.5, _ => lo };
        Pos2::new(x0 + (x1 - x0) * k as f32 / 4.0, y)
    }).collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.2, col)));
}

/// The loop's start, loop-back and end points on a ruler, as the timeline draws them: the span
/// start..end, dim over the one-shot intro (start..loop-back) and bright over the loop
/// (loop-back..end), a flag at each end and a taller tick at the loop-back point where there is an
/// intro. Green while the loop is on and a subtle red while it is off. `x` holds the three points'
/// x; nothing is painted left of `left` or right of `right`.
pub fn paint_ruler_loop(p: &egui::Painter, pal: &Palette, ruler: Rect, left: f32, right: f32, x: (f32, f32, f32), on: bool) {
    let (lhx, mhx, rhx) = x;
    if !(rhx > left && lhx < right) {
        return;
    }
    // green while it is on and a subtle red while it is off: two brightnesses of one colour do
    // not say at a glance which it is
    let base = if on { pal.ok } else { pal.warn };
    let band = |x0: f32, x1: f32, alpha: u8| {
        if x1 > left && x0 < right {
            let fill = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha);
            p.rect_filled(Rect::from_min_max(Pos2::new(x0.max(left), ruler.top()), Pos2::new(x1.min(right), ruler.bottom())), CornerRadius::ZERO, fill);
        }
    };
    let (dim, bright) = if on { (34, 80) } else { (12, 30) };
    band(lhx, mhx, dim);    // one-shot intro
    band(mhx, rhx, bright);  // looped section
    let hcol = if on { pal.ok } else { pal.warn.linear_multiply(0.6) };
    for (hx, dir) in [(lhx, 1.0f32), (rhx, -1.0)] {
        if hx >= left - 1.0 && hx <= right {
            let t = ruler.top();
            p.add(egui::Shape::convex_polygon(vec![Pos2::new(hx, t), Pos2::new(hx + dir * 8.0, t), Pos2::new(hx, t + 8.0)], hcol, Stroke::NONE));
            p.line_segment([Pos2::new(hx, t), Pos2::new(hx, ruler.bottom())], Stroke::new(1.5, hcol));
        }
    }
    // loop-back marker: a taller inner tick (only distinct from `start` when there's an intro).
    if mhx > lhx && mhx >= left && mhx <= right {
        p.line_segment([Pos2::new(mhx, ruler.top()), Pos2::new(mhx, ruler.bottom())], Stroke::new(2.0, lerp_col(hcol, Color32::WHITE, 0.35)));
    }
}

fn paint_chevron(p: &egui::Painter, r: Rect, col: Color32, closed: bool) {
    let c = r.center();
    let s = 3.5;
    let pts = if closed {
        vec![Pos2::new(c.x - s * 0.6, c.y - s), Pos2::new(c.x + s * 0.8, c.y), Pos2::new(c.x - s * 0.6, c.y + s)]
    } else {
        vec![Pos2::new(c.x - s, c.y - s * 0.6), Pos2::new(c.x + s, c.y - s * 0.6), Pos2::new(c.x, c.y + s * 0.8)]
    };
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}

const MIN_LEN_BEATS: f64 = 0.25;
// Left scroll limit: beat 0 is the hard left edge, so the first clip stays flush against
// the header column. Overscrolling left of 0 would open a gap of empty lane well between
// the headers and the clips (looks like a rendering bug after a zoom/scroll).
const MIN_SCROLL_BEATS: f64 = 0.0;
// The scroll bar's thumb never narrower than this, so a view zoomed far in can still be grabbed.
const HBAR_THUMB_MIN: f32 = 16.0;
// An end of the thumb takes a press this far in from its edge, and HBAR_END_OUT out from it.
const HBAR_END: f32 = 5.0;
const HBAR_END_OUT: f32 = 3.0;

// A press on the scroll bar, held: with the pointer's x at the press and the beats a pixel of the
// bar is, both from the bar's span as the press found it, so nothing runs away as the view passes
// the clips' end.
#[derive(Clone, Copy)]
enum HbarGrab {
    // the thumb: the scroll at the press, and the furthest it scrolls
    Move { x0: f32, per_px: f64, s0: f64, furthest: f64 },
    // an end: the beat it stood on, and the other end's, which stays
    End { x0: f32, per_px: f64, at: f64, other: f64, left: bool },
}

// Which end of the thumb a press at `x` takes, true for the left: never more than a third of the
// thumb in from each, so the middle of a narrow one still moves it.
fn hbar_end(thumb: Rect, x: f32) -> Option<bool> {
    let inside = HBAR_END.min(thumb.width() / 3.0);
    if (thumb.left() - HBAR_END_OUT..=thumb.left() + inside).contains(&x) {
        Some(true)
    } else if (thumb.right() - inside..=thumb.right() + HBAR_END_OUT).contains(&x) {
        Some(false)
    } else {
        None
    }
}

// The scroll bar's thumb: on `bar`, which stands for `span` beats from MIN_SCROLL_BEATS, the view's
// `visible` beats from `scroll`, widened about its middle to HBAR_THUMB_MIN and kept on the bar.
fn hbar_thumb(bar: Rect, scroll: f64, visible: f64, span: f64) -> Rect {
    let at = |b: f64| bar.left() + ((b - MIN_SCROLL_BEATS) / span.max(1e-9)) as f32 * bar.width();
    let (x0, x1) = (at(scroll), at(scroll + visible));
    let pad = ((HBAR_THUMB_MIN.min(bar.width()) - (x1 - x0)) / 2.0).max(0.0);
    let (x0, x1) = (x0 - pad, x1 + pad);
    let shift = (bar.left() - x0).max(0.0) - (x1 - bar.right()).max(0.0);
    Rect::from_x_y_ranges((x0 + shift)..=(x1 + shift), bar.y_range())
}
/// Zoom range in pixels per beat. The floor sets how much timeline fits on screen at full
/// zoom-out, and it is low enough to fit a whole song of steps across a narrow window -- a caller
/// whose beat is a step needs 0.4 px for 3000 steps in 1200 px. Below a pixel a beat a
/// clip is a sliver, which a view of the whole song accepts.
pub const MIN_PPB: f32 = 0.05;
pub const MAX_PPB: f32 = 240.0;
const MIN_MARK_PX: f32 = 44.0; // min on-screen spacing between ruler bar labels
const MIN_LINE_PX: f32 = 10.0; // min on-screen spacing between grid lines
const SPLIT_MARK: Color32 = Color32::from_rgb(0xff, 0xd5, 0x33); // ctrl-hover "cut here" line
/// A thin gutter above the ruler holds the playhead's down-arrow, so the arrow sits above the ruler
/// pointing at it rather than inside the number band: the least `LaneView::gutter_h` may be.
pub const MARKER_H: f32 = 9.0;
/// The least a row may be zoomed to, in unscaled pixels: a coloured bar with no room for a label,
/// since a small window with another editor open needs the timeline present, not readable. The
/// wheel zoom and SIDbase's fit-to-room both stop here.
pub const LANE_H_MIN: f32 = 12.0;
/// The most the wheel zooms a row to, in unscaled pixels, where the caller sets no `lane_h_max`.
pub const LANE_H_MAX: f32 = 160.0;

// Smallest power-of-two multiple of a `unit_px`-spaced mark whose on-screen spacing
// clears `min_px`, so ruler labels thin out (every 2nd, 4th, ... bar) as you zoom out
// instead of overprinting into a smear.
fn mark_stride(unit_px: f32, min_px: f32) -> i64 {
    if unit_px <= 0.0 {
        return 1;
    }
    let mut s = 1i64;
    while (s as f32) * unit_px < min_px {
        s *= 2;
    }
    s
}

// The strides a grid thins through as it zooms out, finest first: the halvings of the group that
// divide it, the group's doublings that divide the bar, then the bar's doublings -- so every line
// standing at a zoom falls on the meter's beats and bars (a group of 1 thins by powers of two, as
// does a bar of a power of two beats).
fn grid_levels(group: i64, bar: i64) -> impl Iterator<Item = i64> {
    let sub = (0..62).map(|k| 1i64 << k).take_while(move |&s| s < group).filter(move |s| group % s == 0);
    let mid = (0..62).map(move |k| group.saturating_mul(1 << k)).take_while(move |&s| s < bar).filter(move |s| bar % s == 0);
    sub.chain(mid).chain((0..40).map(move |k| bar.saturating_mul(1 << k)))
}

/// The grid a zoom draws, as (line stride, label stride) in beats and bars: a line every `line`
/// beats, the finest of `grid_levels` whose lines clear MIN_LINE_PX, and a bar number every `label`
/// bars, clear of MIN_MARK_PX. The timeline and the piano roll draw the same grid from this.
pub(crate) fn grid_strides(px_per_beat: f32, group: u32, beats_per_bar: u32) -> (i64, i64) {
    let bar = beats_per_bar.max(1) as i64;
    let line = grid_levels(group.max(1) as i64, bar).find(|&s| s as f32 * px_per_beat >= MIN_LINE_PX).unwrap_or(bar);
    (line, mark_stride(bar as f32 * px_per_beat, MIN_MARK_PX))
}

/// The spacing in beats of the finest line that grid draws: what a drag snaps to, so it lands on
/// a line the composer can see.
pub(crate) fn grid_beats(px_per_beat: f32, group: u32, beats_per_bar: u32) -> f64 {
    grid_strides(px_per_beat, group, beats_per_bar).0 as f64
}

/// A grid line's colour: a bar's brightest, a group's between, a beat's faintest.
pub(crate) fn grid_col(pal: &Palette, beat: i64, group: u32, beats_per_bar: u32) -> Color32 {
    if beat % beats_per_bar.max(1) as i64 == 0 {
        pal.grid
    } else if beat % group.max(1) as i64 == 0 && group > 1 {
        lerp_col(pal.line, pal.grid, 0.5)
    } else {
        pal.line
    }
}

/// The ruler's mark over a grid line, as (its share of the ruler's height, up from the bottom, and
/// its colour): a bar's the whole height, a group's under half, a beat's a quarter -- where the
/// lines below can look alike, the ruler tells them apart. A group of 1 makes every beat a group.
pub(crate) fn ruler_tick(pal: &Palette, beat: i64, group: u32, beats_per_bar: u32) -> (f32, Color32) {
    if beat % beats_per_bar.max(1) as i64 == 0 {
        (1.0, pal.text_dim)
    } else if beat % group.max(1) as i64 == 0 {
        (0.45, lerp_col(pal.grid, pal.text_dim, 0.5))
    } else {
        (0.25, pal.grid)
    }
}

impl LaneView {
    pub fn new() -> Self {
        Self::default()
    }

    fn snap_beat(&self, b: f64) -> f64 {
        if self.snap > 0.0 {
            (b / self.snap).round() * self.snap
        } else {
            b
        }
    }

    /// A clip's move, resize or split, and the playhead put down on the ruler, snap to the grid as
    /// drawn: zoomed out past one line a beat, to the lines still standing rather than to beats the
    /// composer can no longer see. Public for what the caller puts on the ruler by other means.
    pub fn snap_grid(&self, b: f64) -> f64 {
        if self.snap > 0.0 {
            let q = self.snap.max(grid_beats(self.px_per_beat, self.group, self.beats_per_bar));
            (b / q).round() * q
        } else {
            b
        }
    }

    /// Row tops relative to the lane area's top, `tracks.len() + 1` of them so entry `i + 1` is
    /// also row `i`'s bottom. Rows carry their own height since automation strips and clip rows
    /// are not the same size, so every y <-> row conversion goes through this rather than
    /// multiplying by a shared pitch.
    fn row_tops(&self, tracks: &[Track]) -> Vec<f32> {
        let mut tops = Vec::with_capacity(tracks.len() + 1);
        let mut y = 0.0;
        for t in tracks {
            tops.push(y);
            y += t.height.unwrap_or(self.lane_height);
        }
        tops.push(y);
        tops
    }

    /// Whether a clip drag or a selection band is in flight, for a caller deciding what a key
    /// means: Esc belongs to the gesture before it belongs to anything standing behind it.
    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.band.is_some()
    }

    /// Abandon that gesture. The widget moves nothing itself -- it reports what a drag would do and
    /// the caller mirrors it -- so dropping the state is the whole cancel: nothing more is
    /// reported, and the release that follows lands nothing.
    pub fn cancel_drag(&mut self) {
        self.drag = None;
        self.band = None;
    }

    /// The total height of all rows -- what a caller has to give `show` for none of them to be
    /// clipped away. `ruler_h` and the `gutter_h` strip sit above it.
    pub fn rows_height(&self, tracks: &[Track]) -> f32 {
        *self.row_tops(tracks).last().unwrap_or(&0.0)
    }

    /// The row and the beat under `pos`, for `rect` (the rect `show` was given): None outside the
    /// lane rows. The beat is as the pointer stands; `snap_grid` puts it where a move would land.
    /// For a caller taking a drop from outside the widget, whose own response sees no pointer then.
    pub fn row_beat_at(&self, rect: Rect, tracks: &[Track], pos: Pos2) -> Option<(usize, f64)> {
        let top = rect.top() + self.gutter_h + self.ruler_h;
        let (left, right) = (rect.left() + self.header_w, rect.right() - self.tail_w);
        let tops = self.row_tops(tracks);
        let y = pos.y - top;
        if pos.x < left || pos.x >= right || y < 0.0 || y >= *tops.last()? {
            return None;
        }
        Some((tops[1..].partition_point(|&t| t <= y), self.scroll_beats + (pos.x - left) as f64 / self.px_per_beat as f64))
    }

    /// The beat at `x`, for `rect` (the rect `show` was given), as the pointer stands.
    pub fn beat_at(&self, rect: Rect, x: f32) -> f64 {
        self.scroll_beats + (x - (rect.left() + self.header_w)) as f64 / self.px_per_beat as f64
    }

    /// Where beats `from`..`to` of row `row` are drawn, for `rect` (the rect `show` was given).
    pub fn span_rect(&self, rect: Rect, tracks: &[Track], row: usize, from: f64, to: f64) -> Rect {
        let top = rect.top() + self.gutter_h + self.ruler_h;
        let tops = self.row_tops(tracks);
        let x = |b: f64| rect.left() + self.header_w + ((b - self.scroll_beats) * self.px_per_beat as f64) as f32;
        Rect::from_min_max(Pos2::new(x(from), top + tops[row.min(tracks.len())]),
                           Pos2::new(x(to), top + tops[(row + 1).min(tracks.len())]))
    }

    /// The `tail_w`-wide cells reserved down the right edge, one per track, for `rect`
    /// (the rect `show` was given -- i.e. the widget's own response rect). Empty
    /// when no column is reserved. Same geometry the lane rows use, so a caller
    /// painting into these cells lines up with the rows exactly -- which is why it takes the
    /// tracks rather than a count: the rows are not a uniform pitch.
    pub fn tail_rects(&self, rect: Rect, tracks: &[Track]) -> Vec<Rect> {
        if self.tail_w <= 0.0 {
            return Vec::new();
        }
        let top = rect.top() + self.gutter_h + self.ruler_h;
        let tops = self.row_tops(tracks);
        (0..tracks.len())
            .map(|i| {
                Rect::from_min_max(
                    Pos2::new(rect.right() - self.tail_w, top + tops[i]),
                    Pos2::new(rect.right(), top + tops[i + 1]),
                )
            })
            .collect()
    }

    /// Where the last `show` drew each header tag (`Track::tags`): the row and the tag's rect, a
    /// row's in order. A tag the line had no room for is not here. Measured from the text, so
    /// unlike `header_buttons` only a drawn frame can say.
    pub fn header_tags(&self) -> &[(usize, Rect)] {
        &self.tags_drawn
    }

    /// Each track's fifth header button (`Track::extra`) as `show` lays it out for `rect`, or None
    /// where the row draws none: no button given, a row too short or too narrow for it.
    pub fn header_extra(&self, rect: Rect, tracks: &[Track]) -> Vec<Option<Rect>> {
        let top = rect.top() + self.gutter_h + self.ruler_h;
        let tops = self.row_tops(tracks);
        tracks.iter().enumerate().map(|(i, t)| {
            let hdr = Rect::from_min_max(Pos2::new(rect.left(), top + tops[i]), Pos2::new(rect.left() + self.header_w, top + tops[i + 1]));
            let hl = header_layout(hdr);
            (hl.show_btns && hl.show_extra && !t.sub && t.alarm.is_none() && t.extra.is_some()).then_some(hl.extra)
        }).collect()
    }

    /// Each track's header buttons as `show` lays them out for `rect` -- (record, mute, solo, "L") --
    /// or None where the row draws none (a sub-lane, or a row too short for them). For a caller
    /// that has to point at one, such as a UI test: the same `header_layout` the paint and the
    /// hit-test use, over the same row geometry as `tail_rects`.
    pub fn header_buttons(&self, rect: Rect, tracks: &[Track]) -> Vec<Option<[Rect; 4]>> {
        let top = rect.top() + self.gutter_h + self.ruler_h;
        let tops = self.row_tops(tracks);
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let hdr = Rect::from_min_max(
                    Pos2::new(rect.left(), top + tops[i]),
                    Pos2::new(rect.left() + self.header_w, top + tops[i + 1]),
                );
                let hl = header_layout(hdr);
                // An alarmed row draws none of them, so it reports none: an accessor that hands
                // back a rect the paint never filled points a caller (a UI test above all) at
                // empty space, and a click there would read as a button that did nothing.
                (hl.show_btns && !t.sub && t.alarm.is_none()).then_some([hl.rec, hl.mute, hl.solo, hl.legato])
            })
            .collect()
    }

    /// Each row's "+" or "-" (`Track::add_button`, `remove_button`), or None where the row draws
    /// neither -- the same `header_layout` the paint and the hit-test use.
    pub fn lane_tool_buttons(&self, rect: Rect, tracks: &[Track]) -> Vec<Option<Rect>> {
        let top = rect.top() + self.gutter_h + self.ruler_h;
        let tops = self.row_tops(tracks);
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let hdr = Rect::from_min_max(
                    Pos2::new(rect.left(), top + tops[i]),
                    Pos2::new(rect.left() + self.header_w, top + tops[i + 1]),
                );
                let hl = header_layout(hdr);
                ((t.add_button || t.remove_button) && hl.show_add && t.alarm.is_none()).then_some(hl.add)
            })
            .collect()
    }

    /// Each alarmed row's clear button, or None where the row is not alarmed -- the same
    /// `alarm_layout` the paint and the hit-test use, for a caller that has to point at one.
    pub fn alarm_buttons(&self, rect: Rect, tracks: &[Track]) -> Vec<Option<Rect>> {
        let top = rect.top() + self.gutter_h + self.ruler_h;
        let tops = self.row_tops(tracks);
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let hdr = Rect::from_min_max(
                    Pos2::new(rect.left(), top + tops[i]),
                    Pos2::new(rect.left() + self.header_w, top + tops[i + 1]),
                );
                t.alarm.is_some().then(|| alarm_layout(hdr).1)
            })
            .collect()
    }

    /// The loop on the ruler, from its start marker to its end marker, as `show` lays it out for
    /// `rect` and `loop_region` and cut to the ruler -- for a caller that has to point at it.
    pub fn loop_rect(&self, rect: Rect, loop_region: (f64, f64, f64)) -> Rect {
        let ruler = self.ruler_rect(rect);
        let x = |b: f64| ruler.left() + ((b - self.scroll_beats) as f32) * self.px_per_beat;
        Rect::from_x_y_ranges(x(loop_region.0)..=x(loop_region.2), ruler.y_range()).intersect(ruler)
    }

    /// The scroll bar under the rows and its thumb, as last drawn. None while `hbar_h` is 0.
    pub fn hbar_rects(&self) -> Option<(Rect, Rect)> {
        self.last_hbar
    }

    /// The ruler as `show` lays it out for `rect`, under the `gutter_h` strip.
    pub fn ruler_rect(&self, rect: Rect) -> Rect {
        let (left, top) = (rect.left() + self.header_w, rect.top() + self.gutter_h);
        Rect::from_min_max(Pos2::new(left, top), Pos2::new(rect.right(), top + self.ruler_h))
    }

    /// The range's bar in the strip above the ruler, for `rect` and the range (start, end) in beats,
    /// as `show` draws it before cutting it to the view -- for a caller that has to point at it.
    pub fn range_rect(&self, rect: Rect, range: (f64, f64)) -> Rect {
        let left = rect.left() + self.header_w;
        let x = |b: f64| left + ((b - self.scroll_beats) as f32) * self.px_per_beat;
        Rect::from_x_y_ranges(x(range.0)..=x(range.1), (rect.top() + 2.0)..=(rect.top() + self.gutter_h - 2.0))
    }

    /// Draw the timeline filling the available space and return this frame's edits.
    ///
    /// `clip_body` is called once per visible clip after its box is drawn, with the
    /// clip and its on-screen rect and a painter clipped to that rect -- the caller
    /// paints whatever content it likes inside (a note preview, a waveform, ...),
    /// keeping this widget free of any domain concept. Pass `|_, _, _| {}` for none.
    ///
    /// `lane_body` is the same for a `body_owned` row: index, row rect, clipped painter, and the
    /// frame's time axis, with no clip anywhere in it. That is what a row carrying something
    /// other than clips -- an automation strip, an envelope -- paints through. Pass
    /// `|_, _, _, _| {}` for none.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        tracks: &[Track],
        clips: &[Clip],
        // The selected clips. A move drag on one of them carries all of them.
        selected: &[u64],
        // A marked paste destination (lane, beat) on empty space, drawn as an insertion
        // caret. None = nothing marked.
        paste_dest: Option<(usize, f64)>,
        // The focused lane (target of play-along arm), highlighted in its header. None = none.
        focus: Option<usize>,
        // One playhead per lane (voices have independent positions); lane i uses
        // playheads[i], missing entries draw nothing.
        playheads: &[f64],
        // While playing, the beat to keep in view (auto-scroll). None = no follow.
        follow: Option<f64>,
        // The ruler loop range (start, end) in beats + whether it is engaged. Drawn as a Cubase-style
        // band with draggable end handles; dim when disengaged.
        loop_region: (f64, f64, f64), // (start, loop-back, end) in beats
        loop_on: bool,
        // The range drawn red in the strip above the ruler, (start, end) in beats, and set there with
        // Shift (`TimelineEdit::SetRange`). None = none.
        range: Option<(f64, f64)>,
        mut clip_body: impl FnMut(&Clip, Rect, &egui::Painter),
        mut lane_body: impl FnMut(usize, Rect, &egui::Painter, LaneTime),
    ) -> Vec<TimelineEdit> {
        let mut edits = Vec::new();
        let full = ui.available_rect_before_wrap();
        let (rect, resp) = ui.allocate_exact_size(full.size(), Sense::click_and_drag());

        let ruler_rect = self.ruler_rect(rect);
        let ruler_top = ruler_rect.top();
        let lanes_rect = Rect::from_min_max(
            Pos2::new(rect.left() + self.header_w, ruler_top + self.ruler_h),
            Pos2::new(rect.right() - self.tail_w, (rect.bottom() - self.hbar_h).max(ruler_top + self.ruler_h)),
        );
        // under the rows and as wide, a pixel in from the backdrop's edges
        let hbar = (self.hbar_h > 0.0).then(|| {
            Rect::from_min_max(Pos2::new(lanes_rect.left() + 1.0, lanes_rect.bottom() + 1.0), Pos2::new(lanes_rect.right() - 2.0, rect.bottom() - 1.0))
        });

        let left = lanes_rect.left();

        // --- zoom / pan over the lane area (mutates self before the transform
        //     closures below capture the scalar values) ---
        if let Some(hp) = resp.hover_pos() {
            if lanes_rect.contains(hp) || ruler_rect.contains(hp) || hbar.is_some_and(|b| b.contains(hp)) {
                // ctrl/pinch zoom arrives via zoom_delta (egui consumes ctrl+wheel
                // as zoom, so it never shows up in smooth_scroll_delta). Holding
                // shift as well zooms the lane height instead of the time axis.
                let (scroll, zoom, shift) =
                    ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.shift));
                if zoom != 1.0 {
                    if shift {
                        let lo = crate::ts(LANE_H_MIN);
                        let hi = self.lane_h_max.unwrap_or(crate::ts(LANE_H_MAX)).max(lo);
                        self.lane_height = (self.lane_height * zoom).clamp(lo, hi);
                    } else {
                        let anchor = self.scroll_beats + (hp.x - left) as f64 / self.px_per_beat as f64;
                        self.px_per_beat = (self.px_per_beat * zoom).clamp(MIN_PPB, MAX_PPB);
                        self.scroll_beats = anchor - (hp.x - left) as f64 / self.px_per_beat as f64;
                    }
                } else {
                    let dx = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                    self.scroll_beats -= dx as f64 / self.px_per_beat as f64;
                }
                self.scroll_beats = self.scroll_beats.max(MIN_SCROLL_BEATS);
            }
        }

        // --- middle-mouse drag to pan (latched on press so it keeps panning
        //     even if the pointer leaves the widget) ---
        let (mid_down, pdelta, mhp) =
            ui.input(|i| (i.pointer.middle_down(), i.pointer.delta(), i.pointer.hover_pos()));
        if !mid_down {
            self.mid_pan = false;
        } else if !self.mid_pan {
            if mhp.map_or(false, |p| rect.contains(p)) {
                self.mid_pan = true;
            }
        }
        if self.mid_pan {
            self.scroll_beats -= pdelta.x as f64 / self.px_per_beat as f64;
            self.scroll_beats = self.scroll_beats.max(MIN_SCROLL_BEATS);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }

        // --- the scroll bar: the clips' span, and the view where it reaches past their end. A press
        //     on the thumb holds it, one on an end of it holds that end, and one beside it centres
        //     the view there first. ---
        let end = clips.iter().filter(|c| !c.live).map(|c| c.start + c.len).fold(0.0, f64::max);
        let span = |scroll: f64, visible: f64| end.max(scroll + visible) - MIN_SCROLL_BEATS;
        let wide = lanes_rect.width().max(1.0) as f64;
        if let Some(bar) = hbar {
            let visible = wide / self.px_per_beat as f64;
            let (down, pressed, origin) = ui.input(|i| (i.pointer.primary_down(), i.pointer.primary_pressed(), i.pointer.press_origin()));
            let ours = |o: &Pos2| ui.ctx().layer_id_at(*o).is_none_or(|l| l == ui.layer_id() || l.order < ui.layer_id().order);
            if !down {
                self.hbar_grab = None;
            } else if let Some(o) = origin.filter(|o| pressed && self.hbar_grab.is_none() && bar.contains(*o) && ours(o)) {
                let per_px = span(self.scroll_beats, visible) / bar.width().max(1.0) as f64;
                let thumb = hbar_thumb(bar, self.scroll_beats, visible, span(self.scroll_beats, visible));
                let (s, e) = (self.scroll_beats, self.scroll_beats + visible);
                self.hbar_grab = Some(match hbar_end(thumb, o.x) {
                    Some(left) => HbarGrab::End { x0: o.x, per_px, at: if left { s } else { e }, other: if left { e } else { s }, left },
                    None => {
                        if !thumb.x_range().contains(o.x) {
                            self.scroll_beats = (MIN_SCROLL_BEATS + (o.x - bar.left()) as f64 * per_px - visible / 2.0).max(MIN_SCROLL_BEATS);
                        }
                        let furthest = (MIN_SCROLL_BEATS + span(self.scroll_beats, visible) - visible).max(MIN_SCROLL_BEATS);
                        HbarGrab::Move { x0: o.x, per_px, s0: self.scroll_beats, furthest }
                    }
                });
            }
            match (self.hbar_grab, ui.input(|i| i.pointer.interact_pos())) {
                (Some(HbarGrab::Move { x0, per_px, s0, furthest }), Some(p)) => {
                    self.scroll_beats = (s0 + (p.x - x0) as f64 * per_px).clamp(MIN_SCROLL_BEATS, furthest);
                }
                // the end held goes with the pointer, as far as the zoom's range lets the view
                // between it and the other end go
                (Some(HbarGrab::End { x0, per_px, at, other, left }), Some(p)) => {
                    let to = at + (p.x - x0) as f64 * per_px;
                    let (least, most) = (wide / MAX_PPB as f64, wide / MIN_PPB as f64);
                    if left {
                        let start = to.clamp((other - most).max(MIN_SCROLL_BEATS), (other - least).max(MIN_SCROLL_BEATS));
                        self.px_per_beat = ((wide / (other - start).max(least)) as f32).clamp(MIN_PPB, MAX_PPB);
                        self.scroll_beats = start;
                    } else {
                        self.px_per_beat = ((wide / (to.clamp(other + least, other + most) - other)) as f32).clamp(MIN_PPB, MAX_PPB);
                    }
                }
                _ => {}
            }
        }

        // --- follow playback: a jump now and then rather than a locked centre that jitters under
        //     the eye. It comes a bar before the edge, or once the followed beat is out of view, and
        //     leaves a bar behind it -- a quarter of a view narrower than four bars, either way; never
        //     under a hand on the scroll bar ---
        if let Some(fb) = follow.filter(|_| self.hbar_grab.is_none()) {
            let visible = (lanes_rect.width() / self.px_per_beat) as f64;
            if visible > 0.0 {
                let room = (self.beats_per_bar.max(1) as f64).min(visible * 0.25);
                if fb < self.scroll_beats || fb > self.scroll_beats + visible - room {
                    self.scroll_beats = (fb - room).max(MIN_SCROLL_BEATS);
                }
            }
        }

        let scroll_beats = self.scroll_beats;
        let ppb = self.px_per_beat;
        let tops = self.row_tops(tracks);
        let beat_to_x = |b: f64| left + ((b - scroll_beats) as f32) * ppb;
        let x_to_beat = |x: f32| scroll_beats + (x - left) as f64 / ppb as f64;
        // Clamped at `tracks.len()` so `lane_top(i + 1)` is still the bottom of the last row.
        let lane_top = |i: usize| lanes_rect.top() + tops[i.min(tracks.len())];
        let lane_h_of = |i: usize| tops[(i + 1).min(tracks.len())] - tops[i.min(tracks.len())];
        // Rows are not a uniform pitch, so this is a search over the tops rather than a divide.
        let lane_at = |y: f32| {
            let rel = y - lanes_rect.top();
            tops[1..].partition_point(|&t| t <= rel).min(tracks.len().saturating_sub(1))
        };
        // The tracks fill only part of a (possibly tall) lane area; the grid lines,
        // bottom border and playhead stop here so they don't run down through the
        // empty space below the last lane.
        let tracks_bottom = lane_top(tracks.len()).min(lanes_rect.bottom());

        let p = ui.painter().with_clip_rect(rect);
        // --- backdrop ---
        p.rect_filled(rect, CornerRadius::same(4), pal.well);
        p.rect_filled(ruler_rect, CornerRadius::ZERO, pal.header);
        // top-left corner cell (above the track-header column) + ruler underline
        let corner = Rect::from_min_max(Pos2::new(rect.left(), ruler_top), Pos2::new(rect.left() + self.header_w, ruler_top + self.ruler_h));
        p.rect_filled(corner, CornerRadius::ZERO, pal.header);
        if !self.corner_label.is_empty() {
            // +12 left pad matches the "Instruments" header strip on SIDbase's DAW page, so the two
            // section titles line up on the same vertical.
            p.text(
                Pos2::new(corner.left() + 12.0, corner.center().y),
                Align2::LEFT_CENTER,
                &self.corner_label,
                crate::prop(14.0),
                pal.text,
            );
        }
        p.line_segment(
            [Pos2::new(rect.left(), ruler_rect.bottom()), Pos2::new(rect.right(), ruler_rect.bottom())],
            Stroke::new(1.0, pal.grid),
        );

        // --- loop range band on the ruler (start / loop-back / end locators) ---
        {
            let (la, lr, lb) = loop_region;
            paint_ruler_loop(&p, pal, ruler_rect, left, rect.right(), (beat_to_x(la), beat_to_x(lr), beat_to_x(lb)), loop_on);
        }

        // --- the range: a red bar across the strip above the ruler, under the playhead's arrow,
        //     which is drawn later ---
        if let Some(r) = range {
            let bar = self.range_rect(rect, r);
            let bar = Rect::from_x_y_ranges(bar.left().max(left)..=bar.right().min(rect.right()), bar.y_range());
            if bar.width() > 0.0 {
                p.rect_filled(bar, CornerRadius::same(2), pal.warn.linear_multiply(0.8));
                p.rect_stroke(bar, CornerRadius::same(2), Stroke::new(1.0, lerp_col(pal.warn, Color32::BLACK, 0.35)), StrokeKind::Inside);
            }
        }

        // --- grid: beat, group and bar lines, thinned as you zoom out (like the labels) so the
        //     lines never wall up into a solid block ---
        let bpb = self.beats_per_bar.max(1) as i64;
        let first_beat = self.scroll_beats.floor().max(0.0) as i64;
        let last_beat = x_to_beat(lanes_rect.right()).ceil() as i64;
        let (line_stride, label_stride) = grid_strides(ppb, self.group, self.beats_per_bar);
        let grid = p.with_clip_rect(lanes_rect);
        let ticks = p.with_clip_rect(Rect::from_x_y_ranges(lanes_rect.x_range(), ruler_rect.y_range()));
        for b in first_beat..=last_beat {
            let x = beat_to_x(b as f64);
            if b % bpb == 0 && (b / bpb) % label_stride == 0 {
                p.text(
                    Pos2::new(x + 4.0, ruler_rect.center().y),
                    Align2::LEFT_CENTER,
                    format!("{}", b / bpb + 1),
                    crate::mono(11.0),
                    pal.text,
                );
            }
            if b % line_stride == 0 {
                let stroke = Stroke::new(1.0, grid_col(pal, b, self.group, self.beats_per_bar));
                grid.line_segment([Pos2::new(x, lanes_rect.top()), Pos2::new(x, tracks_bottom)], stroke);
                let (share, col) = ruler_tick(pal, b, self.group, self.beats_per_bar);
                let y = ruler_rect.bottom() - ruler_rect.height() * share;
                ticks.line_segment([Pos2::new(x, y), Pos2::new(x, ruler_rect.bottom())], Stroke::new(1.0, col));
            }
        }

        // --- track rows + left header column ---
        let mut tags_drawn = Vec::new();
        for (i, t) in tracks.iter().enumerate() {
            let y = lane_top(i);
            let rh = lane_h_of(i);
            if i % 2 == 1 {
                grid.rect_filled(
                    Rect::from_min_max(Pos2::new(lanes_rect.left(), y), Pos2::new(lanes_rect.right(), y + rh)),
                    CornerRadius::ZERO,
                    pal.panel.linear_multiply(0.5),
                );
            }
            p.line_segment(
                [Pos2::new(lanes_rect.left(), y), Pos2::new(rect.right(), y)],
                Stroke::new(1.0, pal.line),
            );
            let hdr = Rect::from_min_max(Pos2::new(rect.left(), y), Pos2::new(rect.left() + self.header_w, y + rh));
            p.rect_filled(hdr, CornerRadius::ZERO, pal.header);
            if Some(i) == focus {
                // Focused header (play-along target): a brighter fill + an accent underline.
                p.rect_filled(hdr, CornerRadius::ZERO, pal.control.linear_multiply(0.5));
                p.line_segment([hdr.left_bottom(), hdr.right_bottom()], Stroke::new(2.0, pal.accent));
            }
            if t.armed {
                // Green "play-along" bar down the row's left edge (header + lane).
                let bar = Rect::from_min_max(Pos2::new(rect.left(), y), Pos2::new(rect.left() + 4.0, y + rh));
                p.rect_filled(bar, CornerRadius::ZERO, pal.ok);
            }
            p.line_segment([hdr.right_top(), hdr.right_bottom()], Stroke::new(1.0, pal.line));
            if let Some((msg, clear)) = &t.alarm {
                // The alarm owns the header: an opaque fill over everything drawn above (the
                // focus tint, the arm bar) and nothing drawn after it. A composer reading a row
                // that is both alarmed and normal would be reading the normal half.
                let (top, btn) = alarm_layout(hdr);
                // Opaque, in two coats: `linear_multiply` scales alpha as well as colour, so a
                // single tinted coat lets the marks underneath (the arm bar, the focus tint) show
                // through -- and an alarm with an indicator still legible in it is not the thing
                // it replaces.
                p.rect_filled(hdr, CornerRadius::ZERO, pal.header);
                p.rect_filled(hdr, CornerRadius::ZERO, pal.warn.linear_multiply(0.30));
                p.rect_stroke(hdr, CornerRadius::ZERO, Stroke::new(1.0, pal.warn), StrokeKind::Inside);
                // Sized to the header's width rather than fixed: the message is the row's whole
                // content, so it should be as large as the column can carry it.
                let size = (top.width() / (msg.len().max(1) as f32 * 0.62)).clamp(9.0, 17.0);
                p.text(top.center(), Align2::CENTER_CENTER, msg, FontId::monospace(size), pal.warn);
                let hot = resp.hover_pos().map_or(false, |h| btn.contains(h));
                p.rect_filled(btn, CornerRadius::same(3), if hot { pal.control_hover } else { pal.control });
                p.rect_stroke(btn, CornerRadius::same(3), Stroke::new(1.0, pal.warn), StrokeKind::Inside);
                p.text(btn.center(), Align2::CENTER_CENTER, clear, crate::prop(9.5), pal.text);
                continue;
            }
            // A resizable row's grab strip: a short centred grip on its header's bottom edge, the
            // same idiom as `resize::v_resize_handle`, lit while it is under the pointer or held.
            if t.resizable {
                let (gw, cx) = ((hdr.width() * 0.18).min(30.0), hdr.center().x);
                let lit = self.hdr_resize == Some(i)
                    || resp.hover_pos().is_some_and(|pt| pt.x <= hdr.right()
                        && (pt.y - hdr.bottom()).abs() <= RESIZE_GRAB_PX);
                p.line_segment(
                    [Pos2::new(cx - gw, hdr.bottom() - 1.0), Pos2::new(cx + gw, hdr.bottom() - 1.0)],
                    Stroke::new(2.0, if lit { pal.accent } else { pal.line }),
                );
            }
            // Name pinned top-left -- indented and small on a sub-lane, so the row reads as
            // belonging to the one above it rather than as a peer.
            // ...but only where there is a row above to belong to. A sub-lane at the top of the
            // list has no parent, so it keeps the small dim name and loses the indent and the
            // elbow, which would otherwise tie it to nothing.
            // A row too short for the elbow drops it and centres its name instead: at strip
            // height the two-segment elbow is taller than the row it would be drawn in.
            let hl = header_layout(hdr);
            let tied = t.sub && i > 0 && hl.roomy;
            if let Some(closed) = t.collapsed {
                paint_chevron(&p, hl.chevron, pal.text_dim, closed);
            }
            let name_x = hdr.left()
                + if t.collapsed.is_some() { hl.chevron.width() + 8.0 } else if tied { 26.0 } else { 10.0 };
            // Cut short of the header's edge and its "+": a sub-lane's name ("Auto (18)") can
            // outrun the compact column.
            let name_r = if (t.add_button || t.remove_button) && hl.show_add { hl.add.left() - 2.0 } else { hdr.right() };
            let np = p.with_clip_rect(hdr.with_max_x(name_r).intersect(p.clip_rect()));
            if !(hl.compact && !t.sub) {
                let name = np.text(
                    if hl.roomy {
                        Pos2::new(name_x, hdr.top() + 6.0)
                    } else {
                        Pos2::new(name_x, hdr.center().y)
                    },
                    if hl.roomy { Align2::LEFT_TOP } else { Align2::LEFT_CENTER },
                    &t.name,
                    crate::prop(if t.sub { 11.0 } else { 13.0 }),
                    if t.sub { pal.text_dim } else { pal.text },
                );
                if !hl.compact {
                    // Short of the pass-band glyph's slot, which is fixed whether or not it is drawn.
                    let limit = hl.band.left() - crate::ts(4.0);
                    tags_drawn.extend(paint_tags(&np, &t.tags, name, limit, pal).into_iter().map(|r| (i, r)));
                }
            }
            if tied && t.collapsed.is_none() {
                // The elbow that ties it to its parent row, drawn where the meter would be.
                // A chevron already says "this row belongs to something", so they never both run.
                let x = hdr.left() + 14.0;
                p.line_segment([Pos2::new(x, hdr.top()), Pos2::new(x, hdr.top() + 12.0)],
                               egui::Stroke::new(1.0, pal.text_dim));
                p.line_segment([Pos2::new(x, hdr.top() + 12.0), Pos2::new(x + 7.0, hdr.top() + 12.0)],
                               egui::Stroke::new(1.0, pal.text_dim));
            }
            if (t.add_button || t.remove_button) && hl.show_add {
                let hot = resp.hover_pos().map_or(false, |h| hl.add.contains(h));
                p.rect_filled(hl.add, CornerRadius::same(3), if hot { pal.control_hover } else { pal.control });
                p.rect_stroke(hl.add, CornerRadius::same(3), Stroke::new(1.0, pal.line), StrokeKind::Inside);
                if t.add_button {
                    p.text(hl.add.center(), Align2::CENTER_CENTER, "+", crate::prop(12.0), pal.text_dim);
                } else {
                    // The face's hyphen is half the "+"'s arm: drawn instead, as wide as the arm.
                    let (c, w) = (hl.add.center(), crate::ts(3.5));
                    p.hline(c.x - w..=c.x + w, c.y.round() + 0.5, Stroke::new(1.0, pal.text_dim));
                }
            }
            if t.sub {
                // No meter, no mute/solo/arm: a sub-lane carries none of those.
            } else if t.filter {
                // "FLV" (filter voice) tag: this voice drives the filter. Not "FLT" -- that is
                // SIDbase's filter value command, and one label for both reads as "this voice is
                // filtered" to a composer looking for the owner.
                p.rect_filled(hl.flv, CornerRadius::same(3), pal.accent);
                p.text(hl.flv.center(), Align2::CENTER_CENTER, "FLV", crate::prop(9.0), pal.on_accent);
            }
            if t.routed && !t.sub {
                // Outlined where FLV is filled: "passes through" is the weaker, changing fact.
                band_glyph(&p, hl.band, t.bands, pal);
            }
            if !t.sub {
                crate::meter::paint_meter(&p, hl.meter, pal, t.level.clamp(0.0, 1.0), Some(t.peak.clamp(0.0, 1.0)));
            }
            if hl.show_btns && !t.sub {
                let hover = resp.hover_pos();
                let btn = |rect: Rect, label: &str, on: bool, on_fill: Color32| {
                    let hot = hover.map_or(false, |h| rect.contains(h));
                    let fill = if on { on_fill } else if hot { pal.control_hover } else { pal.control };
                    let txt = if on { pal.on_accent } else { pal.text_dim };
                    p.rect_filled(rect, CornerRadius::same(3), fill);
                    p.rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.0, pal.line), StrokeKind::Inside);
                    p.text(rect.center(), Align2::CENTER_CENTER, label, crate::prop(11.0), txt);
                };
                btn(hl.rec, "R", t.rec_armed, pal.warn);
                btn(hl.mute, "M", t.muted, pal.warn);
                btn(hl.solo, "S", t.soloed, pal.ok);
                btn(hl.legato, "L", t.legato, pal.accent);
                if let (true, Some((label, on))) = (hl.show_extra, &t.extra) {
                    btn(hl.extra, label, *on, pal.accent);
                }
            }
        }
        self.tags_drawn = tags_drawn;
        // Close the lane area along the bottom of the last track.
        p.line_segment(
            [Pos2::new(lanes_rect.left(), tracks_bottom), Pos2::new(rect.right(), tracks_bottom)],
            Stroke::new(1.0, pal.line),
        );
        if self.tail_w > 0.0 {
            // Border down the reserved column, the mirror of the header column's.
            p.line_segment(
                [Pos2::new(lanes_rect.right(), lanes_rect.top()), Pos2::new(lanes_rect.right(), tracks_bottom)],
                Stroke::new(1.0, pal.line),
            );
        }
        // Lit while the pointer is on it or holds it, with a grip in each end, as a note's ends have,
        // and the resize pointer over an end.
        self.last_hbar = hbar.map(|bar| {
            let visible = wide / ppb as f64;
            let thumb = hbar_thumb(bar, scroll_beats, visible, span(scroll_beats, visible));
            let over = resp.hover_pos().filter(|q| bar.contains(*q));
            let on_end = over.is_some_and(|q| hbar_end(thumb, q.x).is_some());
            if on_end || matches!(self.hbar_grab, Some(HbarGrab::End { .. })) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            let lit = self.hbar_grab.is_some() || on_end || over.is_some_and(|q| thumb.contains(q));
            p.rect_filled(bar, CornerRadius::same(3), pal.header);
            p.rect_filled(thumb, CornerRadius::same(3), if lit { pal.text_dim } else { pal.text_dim.gamma_multiply(0.5) });
            if lit && thumb.width() >= 3.0 * HBAR_END {
                for x in [thumb.left() + 3.0, thumb.right() - 3.0] {
                    p.vline(x, thumb.y_range().shrink(2.0), Stroke::new(1.0, pal.header));
                }
            }
            (bar, thumb)
        });

        // --- clips ---
        let clip_rect = |c: &Clip| -> Rect {
            let x0 = beat_to_x(c.start);
            let x1 = beat_to_x(c.start + c.len);
            let y0 = lane_top(c.lane) + 2.0;
            Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y0 + lane_h_of(c.lane) - 4.0))
        };
        // A row whose body the caller owns takes no clips at all -- not drawn, not hit-tested,
        // not a drop target. `hit_test` and every lane-index path go through this.
        let owned = |lane: usize| tracks.get(lane).map_or(false, |t| t.body_owned);
        // Hovering a clip lights up every clip of the same group, so the repeats of one
        // pattern are findable across the arrangement. Off during a drag: the moving clip
        // would strobe its group as it crosses others.
        let hover_group = if self.drag.is_none() && !self.mid_pan {
            resp.hover_pos()
                .filter(|hp| lanes_rect.contains(*hp))
                .and_then(|hp| hit_test(clips, tracks, hp, &clip_rect))
                .and_then(|(id, _)| clips.iter().find(|c| c.id == id))
                .map(|c| c.group)
        } else {
            None
        };
        let cp = p.with_clip_rect(lanes_rect);
        for (i, t) in tracks.iter().enumerate() {
            if !t.body_owned {
                continue;
            }
            let lr = Rect::from_min_max(
                Pos2::new(lanes_rect.left(), lane_top(i)),
                Pos2::new(lanes_rect.right(), lane_top(i) + lane_h_of(i)),
            );
            lane_body(i, lr, &cp.with_clip_rect(lr.intersect(lanes_rect)),
                      LaneTime { origin_x: left, scroll_beats, px_per_beat: ppb });
        }
        // The picked clips, for their halos once every clip is drawn.
        let mut halos: Vec<Rect> = Vec::new();
        for c in clips.iter().filter(|c| !c.live).chain(clips.iter().filter(|c| c.live)) {
            if c.lane >= tracks.len() || owned(c.lane) {
                continue;
            }
            let cr = clip_rect(c);
            if cr.right() < lanes_rect.left() || cr.left() > lanes_rect.right() {
                continue;
            }
            let sel = selected.contains(&c.id);
            if sel {
                halos.push(cr);
            }
            let kin = Some(c.group) == hover_group || self.lit_groups.contains(&c.group);
            let round = CornerRadius::same(4);
            cp.rect_filled(cr, round, c.color.linear_multiply(if kin { 0.5 } else { 0.28 }));
            let head = Rect::from_min_max(cr.min, Pos2::new(cr.right(), cr.top() + 15.0));
            cp.rect_filled(head, round, c.color.linear_multiply(if kin { 1.0 } else { 0.85 }));
            let border = if sel {
                Stroke::new(2.0, pal.on_accent)
            } else if kin {
                Stroke::new(1.5, lerp_col(c.color, Color32::WHITE, 0.45))
            } else {
                Stroke::new(1.0, c.color)
            };
            cp.rect_stroke(cr, round, border, StrokeKind::Inside);
            // Caller-painted clip content (e.g. a note-roll preview), under the label.
            clip_body(c, cr, &cp.with_clip_rect(cr.intersect(lanes_rect)));
            // No label on a clip too low to hold one: a row zoomed to a bar shows the block alone.
            // Cut short of the clip's right edge, so a long name does not run on over the clips
            // after it.
            if cr.height() >= crate::ts(13.0) {
                cp.with_clip_rect(cr.with_max_x(cr.right() - 4.0).intersect(cp.clip_rect())).text(
                    Pos2::new(cr.left() + 6.0, head.center().y),
                    Align2::LEFT_CENTER,
                    &c.name,
                    crate::prop(11.0),
                    pal.on_accent,
                );
            }
        }
        // Over the clips beside them, so a row of clips cannot hide which are picked.
        let now = ui.input(|i| i.time);
        for cr in halos {
            crate::util::halo(&cp, cr, CornerRadius::same(4), pal.on_accent, 5.0, now);
        }

        // --- paste-destination caret: an I-beam in the marked lane at the marked beat,
        //     showing where a Ctrl+V paste (or double-click clip) will land ---
        if let Some((dl, db)) = paste_dest {
            if dl < tracks.len() {
                let x = beat_to_x(db);
                if x >= lanes_rect.left() - 1.0 && x <= lanes_rect.right() + 1.0 {
                    let y0 = lane_top(dl) + 2.0;
                    let y1 = y0 + lane_h_of(dl) - 4.0;
                    let st = Stroke::new(2.0, pal.accent);
                    cp.line_segment([Pos2::new(x, y0), Pos2::new(x, y1)], st);
                    cp.line_segment([Pos2::new(x - 4.0, y0), Pos2::new(x + 4.0, y0)], st);
                    cp.line_segment([Pos2::new(x - 4.0, y1), Pos2::new(x + 4.0, y1)], st);
                }
            }
        }

        // --- playheads: one per voice. The line lives in that voice's own lane band (so
        //     the voices loop independently and never wall off into a full-height line
        //     across all lanes); a short tick through the ruler connects it to a down-arrow
        //     in the gutter above the ruler. When the voices coincide these stack into one
        //     continuous line; when they diverge each stays in its own lane. ---
        // While the ruler scrub holds, the heads are drawn at the beat it sets this pass. The caller
        // adopts that `SetPlayhead` only after the pass returns, so `playheads` is where the pointer
        // was a frame ago -- or, during playback, wherever the caller's transport last reported --
        // and a head drawn there would trail the pointer by that much. The press itself still draws
        // `playheads`: the scrub latches below.
        let scrub_beat = ui.input(|i| i.pointer.hover_pos())
            .or_else(|| resp.interact_pointer_pos())
            .map(|p| self.snap_grid(x_to_beat(p.x)).max(0.0));
        let scrub_drawn = scrub_beat.filter(|_| self.scrub && ui.input(|i| i.pointer.primary_down()));
        for (i, &b) in playheads.iter().enumerate().take(tracks.len()) {
            let px = beat_to_x(scrub_drawn.unwrap_or(b));
            if px < lanes_rect.left() || px > lanes_rect.right() {
                continue;
            }
            let stroke = Stroke::new(2.0, pal.playhead);
            p.line_segment([Pos2::new(px, ruler_rect.top()), Pos2::new(px, lanes_rect.top())], stroke);
            let (y0, y1) = (lane_top(i), lane_top(i + 1).min(tracks_bottom));
            if y1 > y0 {
                p.line_segment([Pos2::new(px, y0), Pos2::new(px, y1)], stroke);
            }
            // down-arrow at the foot of the strip above the ruler, tip touching the ruler top
            let y_base = ruler_rect.top() - MARKER_H + 1.0;
            let y_tip = ruler_rect.top() - 1.0;
            p.add(egui::Shape::convex_polygon(
                vec![Pos2::new(px - 5.0, y_base), Pos2::new(px + 5.0, y_base), Pos2::new(px, y_tip)],
                pal.playhead,
                Stroke::NONE,
            ));
        }

        // --- interaction ---
        let pointer = resp.hover_pos().or_else(|| resp.interact_pointer_pos());
        // A press is the timeline's only where nothing stands over it there: a popup floating over
        // the ruler -- a field's -- takes its own presses, and the raw pointer state read below must
        // not start a scrub, a grab or a split under it.
        let own_press = ui.input(|i| i.pointer.press_origin())
            .is_none_or(|o| ui.ctx().layer_id_at(o).is_none_or(|l| l == ui.layer_id() || l.order < ui.layer_id().order));
        let mods = ui.input(|i| i.modifiers);
        // The pick's keys take a clip in or out with a click and draw a band with a drag -- except
        // where a drag's copy is held, which they may be part of; the split's take a press.
        let lm = self.mods;
        let (split, zoom, range_keys) = (lm.split.held(mods), lm.zoom.held(mods), lm.range.held(mods));
        let pick_mod = lm.picking(mods) || split;

        // --- header-edge resize -------------------------------------------------------------
        // The bottom edge of a `resizable` row's header. Latched on press so the drag survives
        // leaving the strip, and reported as a per-frame delta rather than a height: the caller
        // owns what a row's height is made of (a base, a zoom, a per-lane scale) and only it can
        // say what moving the edge means.
        let resize_edge = |pt: Pos2| -> Option<usize> {
            if pt.x > rect.left() + self.header_w {
                return None;
            }
            tracks.iter().enumerate()
                .find(|&(i, t)| {
                    t.resizable && (pt.y - (lane_top(i) + lane_h_of(i))).abs() <= RESIZE_GRAB_PX
                })
                .map(|(i, _)| i)
        };
        let on_resize_edge = pointer.and_then(resize_edge);
        if on_resize_edge.is_some() || self.hdr_resize.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.hdr_resize = None;
        } else if own_press && ui.input(|i| i.pointer.primary_pressed()) {
            self.hdr_resize = on_resize_edge;
        }
        if let Some(i) = self.hdr_resize {
            let dy = ui.input(|inp| inp.pointer.delta().y);
            if dy != 0.0 {
                edits.push(TimelineEdit::ResizeLane { lane: i, delta: dy });
            }
        }

        // Track-header Mute/Solo buttons. Header-column clicks never reach the clip
        // select/scrub paths (those gate on lanes_rect / ruler_rect), so this is
        // independent of them.
        if resp.clicked() && on_resize_edge.is_none() {
            if let Some(pt) = resp.interact_pointer_pos() {
                for (i, t) in tracks.iter().enumerate() {
                    let y = lane_top(i);
                    let hdr = Rect::from_min_max(Pos2::new(rect.left(), y), Pos2::new(rect.left() + self.header_w, y + lane_h_of(i)));
                    if !hdr.contains(pt) {
                        continue;
                    }
                    // An alarmed header draws none of the furniture below, so it hit-tests none
                    // of it: its button, or nothing at all. Not even a focus click -- arming a
                    // voice through a header that is telling you it cannot play is the gesture
                    // this state exists to interrupt.
                    if t.alarm.is_some() {
                        if alarm_layout(hdr).1.contains(pt) {
                            edits.push(TimelineEdit::Alarm(i));
                        }
                        continue;
                    }
                    let hl = header_layout(hdr);
                    // Chevron, "+" and "-" first: all sit inside the header body, which would
                    // otherwise swallow them as a focus click.
                    if t.collapsed.is_some() && hl.chevron.contains(pt) {
                        edits.push(TimelineEdit::ToggleCollapse(i));
                    } else if t.add_button && hl.show_add && hl.add.contains(pt) {
                        edits.push(TimelineEdit::AddLane(i));
                    } else if t.remove_button && hl.show_add && hl.add.contains(pt) {
                        edits.push(TimelineEdit::RemoveLane(i));
                    } else if hl.show_btns && hl.rec.contains(pt) {
                        edits.push(TimelineEdit::ToggleRecord(i));
                    } else if hl.show_btns && hl.legato.contains(pt) {
                        edits.push(TimelineEdit::ToggleLegato(i));
                    } else if hl.show_btns && hl.show_extra && t.extra.is_some() && !t.sub && hl.extra.contains(pt) {
                        edits.push(TimelineEdit::ToggleExtra(i));
                    } else if hl.show_btns && hl.mute.contains(pt) {
                        edits.push(TimelineEdit::ToggleMute(i));
                    } else if hl.show_btns && hl.solo.contains(pt) {
                        edits.push(TimelineEdit::ToggleSolo(i));
                    } else {
                        // Empty header body -> focus this lane (play-along arm target).
                        edits.push(TimelineEdit::HeaderClick(i));
                    }
                }
            }
        }
        if resp.secondary_clicked() {
            if let Some(pt) = resp.interact_pointer_pos() {
                let on = |k: usize| self.header_buttons(rect, tracks).iter().position(|b| b.is_some_and(|b| b[k].contains(pt)));
                let (on_r, on_l) = (on(0), on(3));
                edits.extend(on_l.map(TimelineEdit::LegatoMenu));
                edits.extend(on_r.map(TimelineEdit::RecordMenu));
                if on_l.is_none() && on_r.is_none() && pt.x < rect.left() + self.header_w {
                    for (i, t) in tracks.iter().enumerate() {
                        let y = lane_top(i);
                        let hdr = Rect::from_min_max(Pos2::new(rect.left(), y), Pos2::new(rect.left() + self.header_w, y + lane_h_of(i)));
                        if !hdr.contains(pt) || t.alarm.is_some() {
                            continue;
                        }
                        let hl = header_layout(hdr);
                        let on_extra = hl.show_btns && !t.sub && hl.show_extra && t.extra.is_some() && hl.extra.contains(pt);
                        if on_extra {
                            edits.push(TimelineEdit::ExtraMenu(i));
                            continue;
                        }
                        let on_btn = hl.show_btns && !t.sub && (hl.mute.contains(pt) || hl.solo.contains(pt));
                        let on_tool = (t.collapsed.is_some() && hl.chevron.contains(pt))
                            || ((t.add_button || t.remove_button) && hl.show_add && hl.add.contains(pt));
                        if !on_btn && !on_tool {
                            let tag = self.tags_drawn.iter().filter(|d| d.0 == i).position(|d| d.1.contains(pt));
                            edits.push(match tag {
                                Some(tag) => TimelineEdit::TagMenu { row: i, tag },
                                None => TimelineEdit::HeaderMenu(i),
                            });
                        }
                    }
                }
                if on_l.is_none() && on_r.is_none() && lanes_rect.contains(pt) && pt.y < tracks_bottom && !owned(lane_at(pt.y)) {
                    let b = x_to_beat(pt.x);
                    edits.push(match hit_test(clips, tracks, pt, &clip_rect) {
                        Some((id, _)) => TimelineEdit::ClipMenu { id, at: self.snap_beat(b), split: self.snap_grid(b) },
                        None => TimelineEdit::LaneMenu { lane: lane_at(pt.y), at: self.snap_beat(b) },
                    });
                }
            }
        }

        // hover cursor near a clip edge (only when not doing a modified pick)
        if self.drag.is_none() && !pick_mod {
            if let Some(pt) = pointer {
                if lanes_rect.contains(pt) {
                    if let Some((_, mode)) = hit_test(clips, tracks, pt, &clip_rect) {
                        if matches!(mode, DragMode::ResizeL | DragMode::ResizeR) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        }
                    }
                }
            }
        }

        // Ctrl-hover over a clip: preview where a split would cut (snapped), spanning
        // only the hovered clip -- not the whole lane stack.
        if self.drag.is_none() && split {
            if let Some(pt) = pointer {
                if lanes_rect.contains(pt) {
                    if let Some((id, _)) = hit_test(clips, tracks, pt, &clip_rect) {
                        if let Some(c) = clips.iter().find(|c| c.id == id) {
                            let cr = clip_rect(c);
                            let cx = beat_to_x(self.snap_grid(x_to_beat(pt.x)));
                            grid.line_segment([Pos2::new(cx, cr.top()), Pos2::new(cx, cr.bottom())], Stroke::new(2.0, SPLIT_MARK));
                        }
                    }
                }
            }
        }

        // Ctrl+press on a clip = split. Fired on press (not a clean click) so a tiny movement
        // can't turn it into a drag and swallow the action.
        if split && own_press && ui.input(|i| i.pointer.primary_pressed()) {
            if let Some(pt) = ui.input(|i| i.pointer.press_origin()) {
                if lanes_rect.contains(pt) {
                    if let Some((id, _)) = hit_test(clips, tracks, pt, &clip_rect) {
                        edits.push(TimelineEdit::CtrlClick { id, at: self.snap_grid(x_to_beat(pt.x)) });
                    }
                }
            }
        }

        if resp.drag_started_by(egui::PointerButton::Primary) && !pick_mod {
            // Hit-test the press position, not the current one: by the time
            // drag_started fires the pointer has moved past egui's drag
            // threshold, which would push an edge grab into the clip body.
            if let Some(pt) = ui.input(|i| i.pointer.press_origin()) {
                if lanes_rect.contains(pt) {
                    if let Some((id, mode)) = hit_test(clips, tracks, pt, &clip_rect) {
                        let c = clips.iter().find(|c| c.id == id).unwrap();
                        let grab = x_to_beat(pt.x) - c.start;
                        // A move of a selected clip carries the whole selection; a press on any
                        // other clip takes the selection over. A resize is the one clip's alone.
                        let carried = selected.contains(&id) && matches!(mode, DragMode::Move);
                        let group = clips.iter()
                            .filter(|k| if carried { selected.contains(&k.id) } else { k.id == id })
                            .map(|k| (k.start, k.lane, k.len))
                            .collect();
                        self.drag = Some(Drag { id, mode, grab, group });
                        if !selected.contains(&id) {
                            edits.push(TimelineEdit::Select(Some(id)));
                        }
                    }
                }
            }
        }
        // Shift+drag draws a selection band, from anywhere in the rows, and what it touches joins
        // the selection when it is let go -- and so does a plain drag from off every clip, in a row
        // the caller does not own.
        if resp.drag_started_by(egui::PointerButton::Primary) && lm.drag_copy(mods) == (false, false) && !split {
            self.band = ui.input(|i| i.pointer.press_origin()).filter(|pt| {
                lanes_rect.contains(*pt) && pt.y < tracks_bottom
                    && (lm.picking(mods) || (!owned(lane_at(pt.y)) && hit_test(clips, tracks, *pt, &clip_rect).is_none()))
            });
        }
        if let Some(anchor) = self.band {
            if let Some(pt) = resp.interact_pointer_pos().or(pointer) {
                let r = Rect::from_two_pos(anchor, pt).intersect(lanes_rect);
                let bp = p.with_clip_rect(lanes_rect);
                bp.rect_filled(r, CornerRadius::ZERO, pal.accent.linear_multiply(0.12));
                bp.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
                if resp.drag_stopped_by(egui::PointerButton::Primary) {
                    for c in clips.iter().filter(|c| c.lane < tracks.len() && !owned(c.lane) && !c.live) {
                        if clip_rect(c).intersects(r) {
                            edits.push(TimelineEdit::SelectAdd(c.id));
                        }
                    }
                    edits.push(TimelineEdit::Band { from: x_to_beat(r.left()), to: x_to_beat(r.right()), lanes: (lane_at(r.top()), lane_at(r.bottom())) });
                }
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                self.band = None;
            }
        }

        if let Some(d) = self.drag.clone() {
            if let Some(pt) = resp.interact_pointer_pos() {
                if let Some(c) = clips.iter().find(|c| c.id == d.id) {
                    match d.mode {
                        DragMode::Move => {
                            let start = self.snap_grid(x_to_beat(pt.x) - d.grab).max(0.0);
                            // A row the caller owns plays nothing, so a drag over one holds the
                            // clip where it was rather than dropping it into a lane with no voice.
                            let over = lane_at(pt.y);
                            let lane = if owned(over) { c.lane } else { over };
                            let (clone, copy) = lm.drag_copy(mods);
                            if clone || copy {
                                // A ghost of where each original stays, and a badge on the clip in
                                // hand saying which of the two it drops -- before the release does.
                                let gp = p.with_clip_rect(lanes_rect);
                                for &(gs, gl, glen) in &d.group {
                                    let gy0 = lane_top(gl) + 2.0;
                                    let ghost = Rect::from_min_max(Pos2::new(beat_to_x(gs), gy0),
                                                                   Pos2::new(beat_to_x(gs + glen), gy0 + lane_h_of(gl) - 4.0));
                                    gp.rect_stroke(ghost, CornerRadius::same(4), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
                                }
                                let g = gp.layout_no_wrap(if copy { "+ copy" } else { "+ linked" }.to_string(), crate::prop(10.0), pal.on_accent);
                                let br = Rect::from_min_size(Pos2::new(beat_to_x(start) + 6.0, lane_top(lane) + 4.0), g.size() + egui::vec2(8.0, 2.0));
                                gp.rect_filled(br, CornerRadius::same(6), pal.accent);
                                gp.galley(br.min + egui::vec2(4.0, 1.0), g, pal.on_accent);
                            }
                            edits.push(TimelineEdit::Move { id: d.id, lane, start, clone, copy });
                        }
                        DragMode::ResizeR => {
                            let end = self.snap_grid(x_to_beat(pt.x));
                            let len = (end - c.start).max(MIN_LEN_BEATS);
                            edits.push(TimelineEdit::Resize { id: d.id, start: c.start, len });
                        }
                        DragMode::ResizeL => {
                            let end = c.start + c.len;
                            let start = self.snap_grid(x_to_beat(pt.x)).clamp(0.0, end - MIN_LEN_BEATS);
                            edits.push(TimelineEdit::Resize { id: d.id, start, len: end - start });
                        }
                    }
                }
                ui.ctx().set_cursor_icon(match d.mode {
                    DragMode::Move => egui::CursorIcon::Grabbing,
                    _ => egui::CursorIcon::ResizeHorizontal,
                });
            }
        }

        // The drag lives only while the press that started it is still on this widget. A release the
        // response sees is one ending; the pointer can also leave the window with the button down
        // (alt-tab, or letting go outside it), which reports no release and leaves the button down
        // in `i.pointer`, and the response itself can go out from under the drag when the caller
        // relayouts. Left latched after any of those, the drag answers the next click as a drag and
        // lands a clip wherever that click went.
        if !resp.is_pointer_button_down_on() {
            self.drag = None;
        }

        // Selection clicks are lane-only; a click in the ruler scrubs (below)
        // and must not clear the current selection.
        // Plain click selects; a click on empty lane space also marks a paste
        // destination. A Ctrl click (split) was handled on press; a Shift click takes the clip
        // under it into the selection, or out of it.
        if resp.clicked() && pick_mod && !split {
            if let Some(pt) = resp.interact_pointer_pos().filter(|pt| lanes_rect.contains(*pt)) {
                if let Some((id, _)) = hit_test(clips, tracks, pt, &clip_rect) {
                    edits.push(TimelineEdit::SelectToggle(id));
                    if pt.y < tracks_bottom && !owned(lane_at(pt.y)) {
                        edits.push(TimelineEdit::PasteHere { lane: lane_at(pt.y), at: self.snap_beat(x_to_beat(pt.x)) });
                    }
                }
            }
        }
        if resp.clicked() && !pick_mod {
            if let Some(pt) = resp.interact_pointer_pos() {
                if lanes_rect.contains(pt) {
                    let hit = hit_test(clips, tracks, pt, &clip_rect).map(|(id, _)| id);
                    edits.push(TimelineEdit::Select(hit));
                    // Every click inside an actual track row (not the void below the last lane)
                    // is where a paste goes, on a clip or not -- but the second click of a
                    // double-click on empty space creates a clip instead.
                    if pt.y < tracks_bottom && !owned(lane_at(pt.y)) && !(hit.is_none() && resp.double_clicked()) {
                        edits.push(TimelineEdit::PasteHere { lane: lane_at(pt.y), at: self.snap_beat(x_to_beat(pt.x)) });
                    }
                }
            }
        }

        // Double-click a clip opens it (piano-roll editor); on empty lane space it creates a new clip.
        if resp.double_clicked() && !pick_mod {
            if let Some(pt) = resp.interact_pointer_pos() {
                if lanes_rect.contains(pt) && pt.y < tracks_bottom && !owned(lane_at(pt.y)) {
                    match hit_test(clips, tracks, pt, &clip_rect) {
                        Some((id, _)) => edits.push(TimelineEdit::OpenClip(id)),
                        None => edits.push(TimelineEdit::NewClip { lane: lane_at(pt.y), at: self.snap_beat(x_to_beat(pt.x)) }),
                    }
                }
            }
        }

        // --- body_owned rows: hand the caller the raw gesture -------------------------------
        // Latched on press, like the ruler scrub, so a drag that leaves the row keeps reporting
        // to the row it started in -- an envelope breakpoint dragged to the top of its range
        // would otherwise jump to the row above at the moment it hit the value it was aiming for.
        let snap = self.snap;
        let snap_b = |b: f64| if snap > 0.0 { (b / snap).round() * snap } else { b };
        let lp = |lane: usize, pt: Pos2, kind: PointKind| TimelineEdit::LanePoint {
            lane,
            at: snap_b(x_to_beat(pt.x)),
            raw: x_to_beat(pt.x),
            frac: ((pt.y - lane_top(lane)) / lane_h_of(lane).max(1.0)).clamp(0.0, 1.0),
            row_h: lane_h_of(lane),
            kind,
        };
        let pt_now = resp.interact_pointer_pos().or(pointer);
        if !ui.input(|i| i.pointer.primary_down()) {
            if let (Some((lane, _)), Some(pt)) = (self.lane_grab.take(), pt_now) {
                edits.push(lp(lane, pt, PointKind::Release));
            }
        }
        if let Some(pt) = pt_now {
            let lane = lane_at(pt.y);
            if lanes_rect.contains(pt) && pt.y < tracks_bottom && owned(lane) {
                if own_press && ui.input(|i| i.pointer.primary_pressed()) {
                    self.lane_grab = Some((lane, pt));
                    edits.push(lp(lane, pt, PointKind::Press));
                }
                if resp.double_clicked() {
                    edits.push(lp(lane, pt, PointKind::Double));
                }
                if resp.secondary_clicked() {
                    edits.push(lp(lane, pt, PointKind::Right));
                }
            }
            // Past the click slop only: a press that never moves is a click, and reporting it
            // as a drag would make clicking an existing value overwrite it with whatever was under
            // the pointer. Same threshold egui uses to tell the two apart.
            if let Some((glane, from)) = self.lane_grab {
                let slop = ui.ctx().options(|o| o.input_options.max_click_dist);
                if ui.input(|i| i.pointer.primary_down()) && from.distance(pt) > slop {
                    edits.push(lp(glane, pt, PointKind::Drag));
                }
            }
        }

        let (prim_pressed, prim_down, phover) = ui.input(|i| {
            (i.pointer.primary_pressed() && own_press, i.pointer.primary_down(), i.pointer.hover_pos())
        });

        // --- Ctrl+drag on the ruler: let go, and the view zooms to the span dragged. It takes the
        //     press from the loop grab and the scrub, and a Ctrl+click that does not move does
        //     nothing. ---
        if zoom && phover.is_some_and(|p| ruler_rect.contains(p)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ZoomIn);
        }
        if prim_pressed && zoom {
            self.zoom_drag = phover.filter(|p| ruler_rect.contains(*p)).map(|p| x_to_beat(p.x));
        }
        if let Some(a) = self.zoom_drag {
            if let Some(b) = phover.or_else(|| resp.interact_pointer_pos()).map(|p| x_to_beat(p.x)) {
                let span = Rect::from_x_y_ranges(beat_to_x(a.min(b))..=beat_to_x(a.max(b)), ruler_rect.top()..=lanes_rect.bottom())
                    .intersect(Rect::from_x_y_ranges(lanes_rect.x_range(), ruler_rect.y_range().min..=lanes_rect.bottom()));
                p.rect_filled(span, CornerRadius::ZERO, pal.accent.linear_multiply(0.12));
                p.rect_stroke(span, CornerRadius::ZERO, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
                if !prim_down {
                    if (b - a).abs() * self.px_per_beat as f64 >= 4.0 {
                        self.px_per_beat = (lanes_rect.width() / (b - a).abs() as f32).clamp(MIN_PPB, MAX_PPB);
                        self.scroll_beats = a.min(b).max(MIN_SCROLL_BEATS);
                    }
                    self.zoom_drag = None;
                }
            }
            if !prim_down {
                self.zoom_drag = None;
            }
        }

        // --- loop range: drag an end handle to resize, drag the band to slide the whole range,
        //     click the band (no drag) to toggle engaged. Takes priority over the ruler scrub so
        //     grabbing a locator does not also move the playhead. ---
        // The ruler is split as Cubase's is: its upper half is the loop's, and
        // its lower half -- with the playhead's arrow in the gutter above the ruler -- the
        // playhead's, wherever the loop stands, so a playhead standing on a loop point still drags.
        let gutter = Rect::from_min_max(Pos2::new(ruler_rect.left(), rect.top()), Pos2::new(ruler_rect.right(), ruler_rect.top()));
        let loop_half = |p: Pos2| ruler_rect.contains(p) && p.y < ruler_rect.center().y;
        let on_ruler = |p: Pos2| ruler_rect.contains(p) || gutter.contains(p);
        let (ls, lr, le) = loop_region;
        let loop_xs = (beat_to_x(ls), beat_to_x(lr), beat_to_x(le));
        let in_band = |x: f32| LoopGrab::in_band(x, loop_xs);
        let near_marker = |x: f32| LoopGrab::near(x, loop_xs);
        let press_on_loop = phover.map_or(false, |p| loop_half(p) && (near_marker(p.x) || in_band(p.x)));
        // --- the range: a Shift+drag over the strip above the ruler or over the ruler draws it, or
        //     moves the end it was pressed on, and a Shift+click on it takes it off; a plain drag
        //     on its bar slides it, the playhead's arrow standing on it
        //     staying the playhead's. Such a press is the range's alone: not the loop's, the scrub's
        //     or a click's. ---
        const RANGE_GRAB: f32 = 6.0;
        let on_arrow = |p: Pos2| p.y >= ruler_rect.top() - MARKER_H && p.y <= ruler_rect.top()
            && playheads.iter().take(tracks.len()).any(|&b| (beat_to_x(b) - p.x).abs() <= 5.0);
        let on_bar = |p: Pos2| gutter.contains(p) && !on_arrow(p) && range.is_some_and(|(a, b)| p.x >= beat_to_x(a) && p.x <= beat_to_x(b));
        if prim_pressed && !zoom {
            if let Some(pp) = phover.filter(|p| on_ruler(*p)) {
                if range_keys {
                    // pressed on an end, the other one stays; anywhere else a new range starts there
                    let end = range.and_then(|(a, b)| {
                        let (da, db) = ((pp.x - beat_to_x(a)).abs(), (pp.x - beat_to_x(b)).abs());
                        (da.min(db) <= RANGE_GRAB).then_some(if da <= db { b } else { a })
                    });
                    let anchor = end.unwrap_or_else(|| self.snap_grid(x_to_beat(pp.x)).max(0.0));
                    self.range_grab = Some(RangeGrab { hold: RangeHold::End(anchor), from: pp, dragged: false });
                } else if let Some((a, _)) = range.filter(|_| on_bar(pp)) {
                    self.range_grab = Some(RangeGrab { hold: RangeHold::Slide(x_to_beat(pp.x) - a), from: pp, dragged: false });
                }
            }
        }
        let range_press = self.range_grab.is_some();
        if let Some(g) = self.range_grab {
            let icon = if matches!(g.hold, RangeHold::Slide(_)) { egui::CursorIcon::Grabbing } else { egui::CursorIcon::ResizeHorizontal };
            ui.ctx().set_cursor_icon(icon);
        } else if range_keys && !zoom && phover.is_some_and(|p| on_ruler(p)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if !range_keys && !zoom && phover.is_some_and(|p| on_bar(p)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if let Some(mut g) = self.range_grab {
            if let Some(pt) = phover.or_else(|| resp.interact_pointer_pos()) {
                g.dragged |= pt.distance(g.from) > ui.ctx().options(|o| o.input_options.max_click_dist);
                // while held only, as the loop's drag: a caller commits a drag once the button is up
                if g.dragged && prim_down {
                    match (g.hold, range) {
                        (RangeHold::End(anchor), _) => {
                            let cur = self.snap_grid(x_to_beat(pt.x)).max(0.0);
                            if cur != anchor {
                                edits.push(TimelineEdit::SetRange { start: anchor.min(cur), end: anchor.max(cur) });
                            }
                        }
                        // its start on the grid, its length kept
                        (RangeHold::Slide(off), Some((a, b))) => {
                            let na = self.snap_grid(x_to_beat(pt.x) - off).max(0.0);
                            if na != a {
                                edits.push(TimelineEdit::SetRange { start: na, end: na + (b - a) });
                            }
                        }
                        (RangeHold::Slide(_), None) => {}
                    }
                }
            }
            self.range_grab = Some(g);
            if !prim_down {
                match g.hold {
                    RangeHold::End(_) if !g.dragged && range.is_some_and(|(a, b)| g.from.x >= beat_to_x(a) - RANGE_GRAB && g.from.x <= beat_to_x(b) + RANGE_GRAB) => {
                        edits.push(TimelineEdit::ClearRange);
                    }
                    // a click on the bar is the strip's: the playhead goes there, or a double-click plays from there
                    RangeHold::Slide(_) if !g.dragged => {
                        let at = self.snap_grid(x_to_beat(g.from.x)).max(0.0);
                        edits.push(if resp.double_clicked() { TimelineEdit::PlayFrom(at) } else { TimelineEdit::SetPlayhead(at) });
                    }
                    _ => {}
                }
                self.range_grab = None;
            }
        }
        // ...and it lives only while its press is on this widget, as a clip drag does (below)
        if !resp.is_pointer_button_down_on() {
            self.range_grab = None;
        }
        if !prim_down {
            self.loop_drag = None;
        } else if prim_pressed && !zoom && !range_press {
            if let Some(pp) = phover.filter(|p| loop_half(*p)) {
                self.loop_drag = LoopGrab::at(pp.x, loop_xs, x_to_beat(pp.x) - ls).map(|g| LoopHold::new(g, pp));
            }
        }
        // the loop's points, as the playhead, snap to the lines the zoom draws
        if let Some(mut hold) = self.loop_drag {
            if let Some(pp) = phover.or_else(|| resp.interact_pointer_pos()) {
                let click_dist = ui.ctx().options(|o| o.input_options.max_click_dist);
                if let Some((na, nr, nb)) = hold.drag_to(pp, click_dist, (ls, lr, le), x_to_beat(pp.x), |b| self.snap_grid(b)) {
                    edits.push(TimelineEdit::SetLoop { start: na, repeat: nr, end: nb });
                }
            }
            self.loop_drag = Some(hold);
            let icon = if matches!(hold.grab, LoopGrab::Band(_)) { egui::CursorIcon::Grabbing } else { egui::CursorIcon::ResizeHorizontal };
            ui.ctx().set_cursor_icon(icon);
        } else if !range_press && !range_keys && !zoom && self.zoom_drag.is_none() {
            // and the pointer says what the loop's half does, which nothing drawn on the ruler
            // does: a point resizes, the band between them moves
            if let Some(p) = phover.filter(|p| loop_half(*p)) {
                if near_marker(p.x) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                } else if in_band(p.x) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
            }
        }
        // Clicks inside the band (press+release without a drag -- a band-slide reports no `clicked`):
        // single click seeks like the rest of the ruler, double click toggles the loop engaged. The
        // seek is gated off the marker zones so clicking a locator does not also scrub. The loop-back
        // marker sits inside the band, so near_marker (not just in_band) guards it. A double click on
        // the rest of the ruler plays from there. All of that in the loop's half: in the playhead's,
        // a click is the scrub's below, and a double click plays from there, the band included.
        if zoom || range_press {
            // the ruler's Ctrl press is the zoom's, and a Shift press the range's, above
        } else if resp.double_clicked() {
            if let Some(pp) = resp.interact_pointer_pos() {
                if loop_half(pp) && in_band(pp.x) {
                    edits.push(TimelineEdit::ToggleLoop);
                } else if on_ruler(pp) && !(loop_half(pp) && near_marker(pp.x)) {
                    edits.push(TimelineEdit::PlayFrom(self.snap_grid(x_to_beat(pp.x)).max(0.0)));
                }
            }
        } else if resp.clicked() {
            if let Some(pp) = resp.interact_pointer_pos() {
                if loop_half(pp) && in_band(pp.x) && !near_marker(pp.x) {
                    edits.push(TimelineEdit::SetPlayhead(self.snap_grid(x_to_beat(pp.x)).max(0.0)));
                }
            }
        }
        // the strip above the ruler too, where the range stands
        if let Some(pp) = resp.interact_pointer_pos().filter(|pp| resp.secondary_clicked() && on_ruler(*pp)) {
            edits.push(TimelineEdit::RulerMenu { at: self.snap_grid(x_to_beat(pp.x)).max(0.0) });
        }

        // --- ruler scrub: click or drag the header to move the playhead (latched on press so the
        //     drag keeps scrubbing into the lanes) -- but never when the press landed on the loop. ---
        if !prim_down {
            self.scrub = false;
        } else if prim_pressed && !zoom && !range_press && self.loop_drag.is_none() && !press_on_loop && phover.map_or(false, on_ruler) {
            self.scrub = true;
        }
        if self.scrub {
            if let Some(beat) = scrub_beat {
                edits.push(TimelineEdit::SetPlayhead(beat));
            }
        }

        edits
    }
}

/// Return the clip under `pt` and how a drag there should behave (edge -> resize).
fn hit_test(
    clips: &[Clip],
    tracks: &[Track],
    pt: Pos2,
    clip_rect: &impl Fn(&Clip) -> Rect,
) -> Option<(u64, DragMode)> {
    // topmost = last drawn wins; iterate in reverse
    for c in clips.iter().rev() {
        // Off the end, or on a row whose body the caller owns -- neither draws a clip, so
        // neither may return one. Missing it is how a clip lands where nothing plays it.
        // A live clip is drawn and no press is its.
        if c.live || tracks.get(c.lane).map_or(true, |t| t.body_owned) {
            continue;
        }
        let cr = clip_rect(c);
        if cr.contains(pt) {
            let mode = if (pt.x - cr.left()).abs() <= EDGE_GRAB_PX {
                DragMode::ResizeL
            } else if (cr.right() - pt.x).abs() <= EDGE_GRAB_PX {
                DragMode::ResizeR
            } else {
                DragMode::Move
            };
            return Some((c.id, mode));
        }
    }
    None
}

