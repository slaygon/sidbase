//! A generic undo/redo history: a linear list of states with a cursor. Each state
//! carries a short description for a history view. Recording a new state while the
//! cursor is not at the tip truncates the redo tail (the standard branch-discard).
//! At most [`MAX_STATES`] deep. Kept state-agnostic (`T`) so it is unit-testable
//! without a real Song.

use std::sync::atomic::{AtomicU64, Ordering};

// One count for every history the process makes, so a new song's states never take an id an earlier
// song's did.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub struct History<T> {
    states: Vec<(T, String)>,
    cursor: usize,
    /// The cursor index whose state matches the on-disk file, if any. `dirty` compares the live
    /// cursor to this, so undo/redo back to a saved point clears the modified marker while keeping
    /// the full undo history. `None` once no reachable state matches disk (never saved, or the saved
    /// state was discarded by a diverging edit).
    saved: Option<usize>,
    /// The state the cursor last left -- by an edit, an undo, a redo or a jump -- which [`flip`]
    /// returns to, so two flips are an A/B of the last two states. `None` until the cursor has
    /// moved.
    ///
    /// [`flip`]: History::flip
    back: Option<usize>,
    /// The steps the cursor has taken: a record, and an undo, redo or jump that moved it.
    steps: u64,
    /// Each state's word from outside the state, beside it: a step that changed none of it carries
    /// one (a key bound on the editor's Input tab), and its state is the one before it again.
    extra: Vec<Option<String>>,
    /// Each state's id, unique in the process: what a caller keys what it keeps about a step by,
    /// as indices move when the oldest states drop off.
    ids: Vec<u64>,
}

/// How many states the stack keeps (see the note in [`History::record`]).
pub const MAX_STATES: usize = 256;

impl<T: Clone> History<T> {
    /// Start the history with the initial state (cursor at it, nothing to undo). A freshly loaded or
    /// opened song matches disk, so the initial state is the saved point.
    pub fn new(initial: T, desc: impl Into<String>) -> Self {
        Self { states: vec![(initial, desc.into())], cursor: 0, saved: Some(0), back: None, steps: 0, extra: vec![None], ids: vec![next_id()] }
    }

    /// Record a new current state, discarding any redo tail. Past [`MAX_STATES`] the oldest states
    /// drop off the back.
    pub fn record(&mut self, state: T, desc: impl Into<String>) {
        self.push(state, desc.into(), None);
    }

    /// Record a step that changes no state -- `state` is the current one again -- carrying `extra`,
    /// which [`extras`](History::extras) hands back: the state stays as saved as it was.
    pub fn record_extra(&mut self, state: T, desc: impl Into<String>, extra: String) {
        self.push(state, desc.into(), Some(extra));
    }

    fn push(&mut self, state: T, desc: String, extra: Option<String>) {
        // A diverging edit discards the redo tail; if the saved state lived there, it is gone -- unless
        // it was a step that changed nothing, whose state is still the one it stood on.
        if let Some(s) = self.saved.filter(|&s| s > self.cursor) {
            let held = self.state_of(s);
            self.saved = (held <= self.cursor).then_some(held);
        }
        // the state before the edit is below the cursor, which the truncation keeps
        self.back = Some(self.cursor);
        self.states.truncate(self.cursor + 1);
        self.extra.truncate(self.cursor + 1);
        self.ids.truncate(self.cursor + 1);
        self.states.push((state, desc));
        self.extra.push(extra);
        self.ids.push(next_id());
        self.cursor = self.states.len() - 1;
        self.steps += 1;
        // Every state is a whole song (~20 KB for cooler, ~100 KB for a big import), and the
        // pattern editor records one per keystroke, so an unbounded stack would run into hundreds
        // of MB over a session. Dropping the oldest keeps the worst case ~25 MB.
        if self.states.len() > MAX_STATES {
            let drop = self.states.len() - MAX_STATES;
            self.states.drain(..drop);
            self.extra.drain(..drop);
            self.ids.drain(..drop);
            self.cursor -= drop;
            // The on-disk state can fall off the back: it is then unreachable, so the song counts
            // as modified from here on rather than pointing at the wrong state.
            self.saved = self.saved.and_then(|s| s.checked_sub(drop));
            self.back = self.back.and_then(|b| b.checked_sub(drop));
        }
    }

    /// Mark the current state as saved to disk (clears the dirty flag until the next divergence).
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.cursor);
    }

    /// No state matches disk any more.
    pub fn mark_unsaved(&mut self) {
        self.saved = None;
    }

    /// Whether the live state differs from the last saved-to-disk state.
    pub fn is_dirty(&self) -> bool {
        self.saved.map(|s| self.state_of(s)) != Some(self.state_of(self.cursor))
    }

    // The state the one at `i` is the same as: itself, or for a step that changed nothing the state
    // it stood on, as far back as such steps go.
    fn state_of(&self, mut i: usize) -> usize {
        while i > 0 && self.extra.get(i).is_some_and(|e| e.is_some()) {
            i -= 1;
        }
        i
    }

    /// Each state's extra, oldest -> newest, beside the descriptions.
    pub fn extras(&self) -> Vec<Option<String>> {
        self.extra.clone()
    }

    /// Whether the states at `a` and `b` are one: the same step, or steps between them that changed
    /// nothing.
    pub fn same_state(&self, a: usize, b: usize) -> bool {
        self.state_of(a) == self.state_of(b)
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }
    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.states.len()
    }

    /// Step back one state and return it (None at the oldest state).
    pub fn undo(&mut self) -> Option<T> {
        if self.cursor > 0 {
            self.back = Some(self.cursor);
            self.cursor -= 1;
            self.steps += 1;
            Some(self.states[self.cursor].0.clone())
        } else {
            None
        }
    }

    /// Step forward one state and return it (None at the tip).
    pub fn redo(&mut self) -> Option<T> {
        if self.cursor + 1 < self.states.len() {
            self.back = Some(self.cursor);
            self.cursor += 1;
            self.steps += 1;
            Some(self.states[self.cursor].0.clone())
        } else {
            None
        }
    }

    /// Jump to an absolute index and return that state (None if out of range, or already there).
    pub fn jump(&mut self, index: usize) -> Option<T> {
        if index < self.states.len() && index != self.cursor {
            self.back = Some(self.cursor);
            self.cursor = index;
            self.steps += 1;
            Some(self.states[self.cursor].0.clone())
        } else {
            None
        }
    }

    /// Return to the state the cursor last left; the next flip comes back (None with nothing to
    /// return to).
    pub fn flip(&mut self) -> Option<T> {
        self.jump(self.back?)
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }
    /// The id of the state the cursor stands on.
    pub fn id(&self) -> u64 {
        self.ids[self.cursor]
    }
    pub fn steps(&self) -> u64 {
        self.steps
    }
    /// The state [`flip`](History::flip) returns to.
    pub fn back(&self) -> Option<usize> {
        self.back
    }
    /// The descriptions, oldest -> newest (for a history view).
    pub fn descriptions(&self) -> Vec<String> {
        self.states.iter().map(|(_, d)| d.clone()).collect()
    }
}

