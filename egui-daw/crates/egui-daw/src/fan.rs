//! A crowded run of marks, fanned out into an evenly spaced row you can aim at.
//!
//! A lane that places one mark per event puts them wherever the events are, which at any zoom
//! that fits a useful span means clusters no pointer can pick apart. This spreads the cluster
//! nearest the pointer into a row above the lane, each entry leading back to where its mark
//! really is, and holds that row open on its own bounds rather than on the cluster's -- the row
//! is far wider than what it stands for, so a proximity test against the cluster closes it half
//! way to the end entries.
//!
//! The rules, which SIDbase's signal-path writes lane also carries a copy of: an entry picks over
//! its whole slot (a 1px mark inside a 13px slot keeps the pixel-wide target the row exists to
//! replace), the latch survives a pan because it is an identity and not an index, and leaving has
//! a grace period because a row that shuts the instant the pointer slips off cannot be walked
//! back onto.

use egui::{Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Ui, pos2};

use crate::theme::Palette;

/// One mark the lane drew: where it is, what identifies it across frames, and how it reads.
pub struct FanEntry<'a> {
    /// Where the mark itself was drawn. The entry's leader line runs back to this.
    pub x: f32,
    /// Stable across frames and pans -- the latched row is found by this, never by index.
    pub id: u64,
    pub color: Color32,
    /// Drawn in the entry's cell when the slot is wide enough. May be empty.
    pub tag: &'a str,
}

#[derive(Clone, Copy)]
pub struct FanCfg {
    /// Slot width in the fanned row.
    pub pitch: f32,
    /// Marks closer together than this belong to one cluster.
    pub gap: f32,
    /// How near the pointer has to come to a cluster to open it.
    pub near: f32,
    /// Seconds the row stays up after the pointer leaves.
    pub grace: f64,
}

impl Default for FanCfg {
    fn default() -> Self {
        Self { pitch: 13.0, gap: 3.0, near: 26.0, grace: 0.6 }
    }
}

/// The row as laid out, for a caller that needs to aim at it (a test, a hit test of its own).
/// `first`/`len` index the entry slice the row was built from.
#[derive(Clone, Copy)]
pub struct FanRow {
    pub rect: Rect,
    pub pitch: f32,
    pub first: usize,
    pub len: usize,
    /// The x span of the marks this row stands for. The row is normally far wider, which is the
    /// whole reason it holds open on its own bounds -- and a caller checking that rule has to be
    /// able to see that the two differ at all.
    pub src: (f32, f32),
}

impl FanRow {
    /// Centre of entry `k` of this row (0-based within the row).
    pub fn entry_centre(&self, k: usize) -> Pos2 {
        pos2(self.rect.left() + self.pitch * (k as f32 + 0.5), self.rect.center().y)
    }
}

#[derive(Default)]
pub struct Fan {
    /// (identity of the run's first entry, the time it was last held).
    open: Option<(u64, f64)>,
}

pub struct FanOut {
    /// The row drawn this frame, if one is open.
    pub row: Option<FanRow>,
    /// Index into the entry slice of the entry under the pointer.
    pub picked: Option<usize>,
}

impl Fan {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lay the row out, draw it, and say which entry the pointer is on.
    ///
    /// `entries` must be in ascending `x`. `lane` is the strip the marks live in (used to bound
    /// the row and to decide when the pointer is near enough to open one); `band` is the row's
    /// own (top, bottom), normally just above the lane.
    pub fn show(
        &mut self,
        ui: &Ui,
        pal: &Palette,
        entries: &[FanEntry<'_>],
        lane: Rect,
        band: (f32, f32),
        cfg: FanCfg,
    ) -> FanOut {
        let hover = ui.ctx().pointer_hover_pos();
        let (fy0, fy1) = band;
        // Runs with no cfg.gap-wide hole in them, packed tighter than the fan pitch -- anything
        // already legible is left alone.
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < entries.len() {
            let mut j = i + 1;
            while j < entries.len() && entries[j].x - entries[j - 1].x <= cfg.gap {
                j += 1;
            }
            if j - i > 1 && entries[j - 1].x - entries[i].x < (j - i - 1) as f32 * cfg.pitch {
                runs.push((i, j));
            }
            i = j;
        }
        // Row geometry for a run, so where it will be drawn can be hit-tested before drawing it.
        let row_of = |i: usize, j: usize| -> FanRow {
            // A long run at the full pitch is wider than the lane: fit it rather than fan half of
            // it off the edge.
            let pitch = cfg.pitch.min((lane.width() - 10.0) / (j - i - 1) as f32);
            let w = (j - i - 1) as f32 * pitch;
            let mid = (entries[i].x + entries[j - 1].x) * 0.5;
            let start = (mid - w * 0.5).clamp(
                lane.left() + pitch * 0.5,
                (lane.right() - pitch * 0.5 - w).max(lane.left() + pitch * 0.5),
            );
            FanRow {
                rect: Rect::from_min_max(pos2(start - pitch * 0.5, fy0), pos2(start + w + pitch * 0.5, fy1)),
                pitch,
                first: i,
                len: j - i,
                src: (entries[i].x, entries[j - 1].x),
            }
        };
        let now = ui.ctx().input(|i| i.time);
        // Which run the latch names, if it is still on screen. Identity is the run's first entry,
        // so a pan carries the open row with its cluster instead of dropping it.
        let held = self.open.and_then(|(id, _)| runs.iter().copied().find(|&(i, _)| entries[i].id == id));
        // Inside the open row keeps it open, wherever the cluster itself is; that is the whole
        // point of the latch. Generous, because leaving by a pixel while travelling to an end
        // entry is the failure this replaces.
        let inside = held.zip(hover).is_some_and(|((i, j), hp)| row_of(i, j).rect.expand(8.0).contains(hp));
        // Otherwise the nearest crowded cluster to a pointer down in the lane opens one.
        let near = hover
            .filter(|hp| !inside && Rect::from_min_max(pos2(lane.left(), fy0), pos2(lane.right(), lane.bottom())).contains(*hp))
            .and_then(|hp| {
                runs.iter()
                    .copied()
                    .map(|(i, j)| {
                        let (lo, hi) = (entries[i].x, entries[j - 1].x);
                        ((i, j), if hp.x < lo { lo - hp.x } else { (hp.x - hi).max(0.0) })
                    })
                    .filter(|&(_, d)| d <= cfg.near)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(r, _)| r)
            });
        let open = match (near, held) {
            (Some(r), _) => {
                self.open = Some((entries[r.0].id, now));
                Some(r)
            }
            (None, Some(r)) => {
                if inside {
                    self.open = Some((entries[r.0].id, now));
                } else if now - self.open.map_or(now, |(_, t)| t) > cfg.grace {
                    self.open = None;
                }
                // The grace expires on a clock, not on an event, so ask for the frame that ends it.
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(
                    (cfg.grace * 1000.0) as u64 + 50,
                ));
                self.open.map(|_| r)
            }
            (None, None) => {
                self.open = None;
                None
            }
        };
        let Some((i, j)) = open else { return FanOut { row: None, picked: None } };
        let row = row_of(i, j);
        let p = ui.painter_at(Rect::from_min_max(pos2(lane.left(), fy0.min(lane.top())), lane.max));
        p.rect_filled(row.rect, CornerRadius::same(2), pal.window);
        p.rect_stroke(row.rect, CornerRadius::same(2), Stroke::new(1.0, pal.grid), egui::StrokeKind::Inside);
        let mut picked = None;
        for (k, e) in entries[i..j].iter().enumerate() {
            let fx = row.rect.left() + row.pitch * (k as f32 + 0.5);
            // A cell the width of its slot, not a tick: the row exists to be hit, and a 1px mark
            // in a 13px slot reads as a 1px target however wide the slot really is.
            let cell = Rect::from_min_max(
                pos2(fx - row.pitch * 0.5 + 1.0, row.rect.top() + 2.0),
                pos2(fx + row.pitch * 0.5 - 1.0, row.rect.bottom() - 2.0),
            );
            // The whole slot picks, over the row's full height -- the cell is drawn inset, and
            // hit-testing the drawn shape would hand back the pixel-wide target this replaces.
            let on = hover.is_some_and(|hp| row.rect.contains(hp) && (hp.x - fx).abs() <= row.pitch * 0.5);
            p.line_segment(
                [pos2(fx, row.rect.bottom()), pos2(e.x, lane.top() + 1.0)],
                Stroke::new(if on { 1.5 } else { 1.0 }, e.color.gamma_multiply(if on { 1.0 } else { 0.35 })),
            );
            p.rect_filled(cell, CornerRadius::same(2), e.color.gamma_multiply(if on { 1.0 } else { 0.55 }));
            if !e.tag.is_empty() && row.pitch >= 11.0 {
                let ink = if on { pal.window } else { pal.text };
                p.text(cell.center(), egui::Align2::CENTER_CENTER, &e.tag[..e.tag.len().min(3)],
                       FontId::monospace((row.pitch * 0.55).clamp(6.0, 9.0)), ink);
            }
            if on {
                picked = Some(i + k);
                p.rect_stroke(cell.expand(1.0), CornerRadius::same(2), Stroke::new(1.0, pal.on_accent), egui::StrokeKind::Outside);
            }
        }
        FanOut { row: Some(row), picked }
    }

    /// Is a row open? (For a caller that reports its own state.)
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
}
