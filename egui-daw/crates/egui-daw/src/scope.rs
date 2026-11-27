//! Oscilloscope widgets. `Scope` draws a single sample buffer as a triggered trace
//! (zero-cross aligned so it stands still frame to frame); `WaveScope` draws a
//! scrolling min/max envelope of a longer signal; `Spectrum` draws levels per band as
//! columns of lit cells. All are domain-neutral: the caller supplies the samples or
//! levels, colours and gain -- no audio engine here.

use egui::{pos2, vec2, Color32, CornerRadius, Mesh, Painter, Rect, Response, Sense, Shape, Stroke, Ui};

use crate::theme::Palette;

/// A single-trace oscilloscope. One instance can draw any voice (it holds no
/// per-signal state); pass the samples, trace colour and a linear gain.
pub struct Scope {
    pub height: f32,
    muted: bool,
    unipolar: bool,
}

impl Default for Scope {
    fn default() -> Self {
        Self { height: 52.0, muted: false, unipolar: false }
    }
}

impl Scope {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// Mark this channel muted: the trace is dimmed and a diagonal hatch is drawn over
    /// the well, so a silenced voice reads as "off" at a glance.
    pub fn muted(mut self, m: bool) -> Self {
        self.muted = m;
        self
    }

    /// Draw a non-negative signal (an envelope, not a waveform) as a level rising from the
    /// bottom of the well, drawn as a per-column min/max band rather than point-sampled. With
    /// several samples per pixel and a buffer that scrolls, any single-value-per-column scheme
    /// keeps re-picking which sample it shows and the trace shimmers; a band shows the whole
    /// column. Also skips the zero-cross trigger, which never fires on a never-negative signal.
    pub fn unipolar(mut self, u: bool) -> Self {
        self.unipolar = u;
        self
    }

    /// Draw `samples` (i16 PCM) as a trace across the full available width. The trace
    /// is aligned to the first rising zero-crossing in the first half of the buffer so
    /// it does not jitter horizontally between frames. Senses clicks (returns the
    /// `Response`) so the caller can toggle mute.
    pub fn show(&self, ui: &mut Ui, pal: &Palette, samples: &[i16], color: Color32, gain: f32) -> Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::click());
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, CornerRadius::same(3), pal.well);
        let mid = rect.center().y;
        p.line_segment(
            [pos2(rect.left(), mid), pos2(rect.right(), mid)],
            Stroke::new(1.0, Color32::from_white_alpha(18)),
        );
        let trace = if self.muted { color.linear_multiply(0.28) } else { color };
        if self.unipolar && samples.len() >= 2 {
            let n = samples.len();
            let w = rect.width().max(1.0);
            let base = rect.bottom() - 1.0;
            let span = rect.height() - 2.0;
            let cols = w as usize;
            // Draw each column as its min..max span, not a polyline through one decimated
            // value. The buffer scrolls by a whole number of samples per producer frame while
            // samples-per-column is fractional, so any single-value-per-column scheme keeps
            // re-picking which sample it shows and the trace shimmers. A min/max band is
            // stable: partial columns shift the band edges instead of making detail vanish.
            let y = |v: i16| base - ((v as f32 / 32768.0) * gain).clamp(0.0, 1.0) * span;
            let mut top = Vec::with_capacity(cols + 1);
            for x in 0..=cols {
                // x runs to `cols` inclusive, so x/w reaches 1.0 and lo can land on n:
                // clamp lo below n before widening hi, or hi = lo + 1 overshoots the slice.
                let lo = (((x as f32 / w) * n as f32) as usize).min(n - 1);
                let hi = ((((x + 1) as f32) / w) * n as f32).ceil() as usize;
                let hi = hi.clamp(lo + 1, n);
                let col = &samples[lo..hi];
                let hiv = col.iter().copied().max().unwrap_or(0);
                let lov = col.iter().copied().min().unwrap_or(0);
                let px = rect.left() + x as f32;
                p.line_segment([pos2(px, y(lov)), pos2(px, y(hiv))], Stroke::new(1.0, trace));
                top.push(pos2(px, y(hiv)));
            }
            p.add(Shape::line(top, Stroke::new(1.5, trace)));
        } else if samples.len() >= 2 {
            let n = samples.len();
            // Trigger: first rising zero-crossing in the first half (the standard scope
            // trick -- keeps a periodic waveform anchored instead of sliding).
            let mut start = 0;
            for i in 1..(n / 2).max(1) {
                if samples[i - 1] < 0 && samples[i] >= 0 {
                    start = i;
                    break;
                }
            }
            let span = (n - start).max(1) as f32;
            let w = rect.width().max(1.0);
            let amp = rect.height() * 0.5 - 2.0;
            let cols = w as usize;
            let mut pts = Vec::with_capacity(cols + 1);
            for x in 0..=cols {
                let idx = start + ((x as f32 / w) * span) as usize;
                let s = samples.get(idx).copied().unwrap_or(0);
                let a = ((s as f32 / 32768.0) * gain).clamp(-1.0, 1.0);
                pts.push(pos2(rect.left() + x as f32, mid - a * amp));
            }
            p.add(Shape::line(pts, Stroke::new(1.5, trace)));
        }
        if self.muted {
            mute_hatch(&p, rect);
        }
        resp
    }
}

// Half-transparent diagonal hatch across a well = muted marker. 45deg lines (dy == -height)
// stepped along x; `p` clips them to the well.
fn mute_hatch(p: &Painter, rect: Rect) {
    let hatch = Color32::from_rgba_unmultiplied(0xb4, 0xbe, 0xcf, 42);
    let h = rect.height();
    let mut x = rect.left() - h;
    while x < rect.right() {
        p.line_segment([pos2(x, rect.bottom()), pos2(x + h, rect.top())], Stroke::new(1.0, hatch));
        x += 10.0;
    }
}

/// A scrolling min/max envelope of a long signal (e.g. a rolling main-output view).
/// The caller owns the bin data and the clock that scrolls it.
pub struct WaveScope {
    pub height: f32,
    bins: usize,
}

impl WaveScope {
    /// `bins` is the number of bins spanning the visible window (must match how the
    /// producer decimates -- e.g. the backend's MAIN_BINS).
    pub fn new(bins: usize) -> Self {
        Self { height: 88.0, bins: bins.max(1) }
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// `flat` is interleaved [min, max, min, max, ...] oldest -> newest; `produced`
    /// is the monotonic total bin count, the absolute index one past `flat`'s newest bin.
    /// `head` is where the signal stands at this paint, in the same bins and fractional,
    /// which the right edge shows. It has to come from the producer's own clock read at
    /// the paint: bins arrive in bursts (an audio buffer at a time), and a head eased
    /// toward `produced` speeds up after each burst and slows before the next, which
    /// reads as judder however it is tuned.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        flat: &[i16],
        produced: u64,
        head: f64,
        fill: Color32,
        edge: Color32,
        mid_col: Color32,
        gain: f32,
    ) -> Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::click());
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, CornerRadius::same(3), pal.well);
        let (w, h) = (rect.width(), rect.height());
        let midy = rect.center().y;
        let amp = h * 0.5 - 1.0;
        // faint grid: 1s vertical divisions (the window is ~4s) + quarter horizontals
        for g in 1..4 {
            let x = rect.left() + (g as f32 / 4.0) * w;
            p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, pal.grid));
        }
        for fy in [0.25f32, 0.75] {
            let y = rect.top() + fy * h;
            p.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, pal.grid));
        }
        let produced_f = produced as f64;
        let head = head.min(produced_f);
        // red centre line under the fill (shows through in quiet gaps)
        p.line_segment([pos2(rect.left(), midy), pos2(rect.right(), midy)], Stroke::new(1.0, mid_col));
        let n = flat.len() / 2;
        if n == 0 {
            return resp;
        }
        let dx = w / self.bins as f32;
        let base_abs = produced_f - n as f64; // absolute bin index of flat[0]
        let yhi = |i: usize| midy - ((flat[i * 2 + 1] as f32 / 32768.0) * gain).clamp(-1.0, 1.0) * amp;
        let ylo = |i: usize| midy - ((flat[i * 2] as f32 / 32768.0) * gain).clamp(-1.0, 1.0) * amp;
        let xat = |i: usize| rect.left() + w - ((head - (base_abs + i as f64)) as f32) * dx;
        // Fill the envelope with per-bin vertical spans (robust for a concave band),
        // then trace the top (max) and bottom (min) edges.
        let fw = dx.max(1.0);
        let mut top = Vec::with_capacity(n);
        let mut bot = Vec::with_capacity(n);
        for i in 0..n {
            let x = xat(i);
            p.line_segment([pos2(x, yhi(i)), pos2(x, ylo(i))], Stroke::new(fw, fill));
            top.push(pos2(x, yhi(i)));
            bot.push(pos2(x, ylo(i)));
        }
        p.add(Shape::line(top, Stroke::new(1.0, edge)));
        p.add(Shape::line(bot, Stroke::new(1.0, edge)));
        resp
    }
}

const BOX_GAP: f32 = 4.0;
const BAR_FALL: f32 = 1.6; // full heights a second
const PEAK_HOLD: f32 = 0.45; // seconds
const PEAK_FALL: f32 = 0.9; // full heights a second

#[derive(Clone, Copy, Default)]
struct Bar {
    level: f32,
    peak: f32,
    hold: f32,
}

// What a column's bar lights on row `r` of `rows`, counted from the bottom: its body, and the
// one cell its recent peak stands on above that.
fn row_lit(bar: Bar, rows: usize, r: usize) -> bool {
    let lit = (bar.level * rows as f32).round() as usize;
    let peak = (bar.peak * rows as f32).round() as usize;
    r < lit || (peak > lit && r + 1 == peak)
}

// Lights added together, then scaled back to the brightest of them: the hue moves toward what
// is shared and the cell stays as bright as one light, where a plain sum would burn to white.
fn blend(lights: impl Iterator<Item = Color32>) -> Option<Color32> {
    let (mut sum, mut top, mut any) = ([0f32; 3], 0u8, false);
    for c in lights {
        sum[0] += c.r() as f32;
        sum[1] += c.g() as f32;
        sum[2] += c.b() as f32;
        top = top.max(c.r()).max(c.g()).max(c.b());
        any = true;
    }
    any.then(|| {
        let k = top as f32 / sum[0].max(sum[1]).max(sum[2]).max(1.0);
        Color32::from_rgb((sum[0] * k).round() as u8, (sum[1] * k).round() as u8, (sum[2] * k).round() as u8)
    })
}

/// How `Spectrum` lays out its channels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SpectrumLayout {
    /// One box, one bar a band: a cell two channels reach takes both colours.
    Merged,
    /// One box, each band's bar split into a strip per channel.
    Split,
    /// A box each.
    Apart,
}

/// Levels per band as columns of lit cells, several channels to a box or a box each. Holds
/// only the bars' motion: they rise at once, fall slowly, and leave a cell at their peak.
pub struct Spectrum {
    pub height: f32,
    bars: Vec<Vec<Bar>>,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self { height: 88.0, bars: Vec::new() }
    }
}

impl Spectrum {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many bands per channel suit a width split over `boxes` boxes.
    pub fn bands(width: f32, boxes: usize) -> usize {
        let each = (width - BOX_GAP * (boxes as f32 - 1.0)) / boxes as f32;
        ((each / 22.0).round() as usize).clamp(8, 64)
    }

    /// How many points suit a curve across `width`.
    pub fn points(width: f32) -> usize {
        ((width / 2.0).round() as usize).clamp(64, 1024)
    }

    // Moves every bar toward `levels`; true while any is still falling.
    fn step(&mut self, levels: &[Vec<f32>], dt: f32) -> bool {
        let n = levels.first().map_or(0, Vec::len);
        if self.bars.len() != levels.len() || self.bars.first().map_or(0, Vec::len) != n {
            self.bars = vec![vec![Bar::default(); n]; levels.len()];
        }
        let mut moving = false;
        for (bars, levels) in self.bars.iter_mut().zip(levels) {
            for (b, &l) in bars.iter_mut().zip(levels) {
                b.level = l.max(b.level - BAR_FALL * dt).max(0.0);
                if b.level >= b.peak {
                    (b.peak, b.hold) = (b.level, PEAK_HOLD);
                } else if b.hold > 0.0 {
                    b.hold -= dt;
                } else {
                    b.peak = (b.peak - PEAK_FALL * dt).max(b.level);
                }
                moving |= b.level > l || b.peak > b.level;
            }
        }
        moving
    }

    fn paint(&self, p: &Painter, rect: Rect, channels: &[(usize, Color32)], slots: usize) {
        let mut mesh = Mesh::default();
        for (cell, color) in self.cells(rect, channels, slots, p.pixels_per_point()) {
            mesh.add_colored_rect(cell, color);
        }
        p.add(mesh);
    }

    // Every cell of a box, in its colour. `slots` above 1 gives each channel a strip of every
    // column, by the channel's index, so a channel left out of `channels` leaves its strip dark.
    fn cells(&self, rect: Rect, channels: &[(usize, Color32)], slots: usize, ppp: f32) -> Vec<(Rect, Color32)> {
        use egui::emath::GuiRounding as _;
        let cols = self.bars.first().map_or(0, Vec::len);
        let inner = rect.shrink(3.0);
        let rows = ((inner.height() / 5.0) as usize).clamp(4, 40);
        let (cw, rh) = (inner.width() / cols.max(1) as f32, inner.height() / rows as f32);
        let col_gap = if cw >= 8.0 { 2.0 } else { 1.0 };
        // Each strip's share of a column, the 1 px between strips included.
        let strip = (cw - col_gap + 1.0) / slots as f32;
        let mut out = Vec::with_capacity(cols * slots * rows);
        for c in 0..cols {
            let left = inner.left() + cw * c as f32;
            for s in 0..slots {
                let x0 = (left + strip * s as f32).round_to_pixels(ppp);
                let x1 = (left + strip * (s + 1) as f32 - 1.0).round_to_pixels(ppp);
                for r in 0..rows {
                    let y1 = (inner.bottom() - rh * r as f32).round_to_pixels(ppp);
                    let y0 = (inner.bottom() - rh * (r + 1) as f32).round_to_pixels(ppp) + 1.0;
                    let lit = channels.iter()
                        .filter(|(v, _)| (slots == 1 || *v == s) && row_lit(self.bars[*v][c], rows, r))
                        .map(|&(_, col)| col);
                    out.push((Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)), blend(lit).unwrap_or(Color32::from_white_alpha(10))));
                }
            }
        }
        out
    }

    /// `levels` holds a channel's bands, 0..=1, every channel the same length (`bands`). A muted
    /// channel is left out of a shared box, and dimmed and hatched in one of its own.
    pub fn show(&mut self, ui: &mut Ui, pal: &Palette, levels: &[Vec<f32>], colors: &[Color32], muted: &[bool], layout: SpectrumLayout) -> Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::click());
        if self.step(levels, ui.input(|i| i.stable_dt).min(0.1)) {
            ui.ctx().request_repaint();
        }
        let p = ui.painter().with_clip_rect(rect);
        let n = levels.len();
        if layout == SpectrumLayout::Apart {
            let w = (rect.width() - BOX_GAP * (n as f32 - 1.0)) / n as f32;
            for v in 0..n {
                let r = Rect::from_min_size(rect.min + vec2(v as f32 * (w + BOX_GAP), 0.0), vec2(w, rect.height()));
                p.rect_filled(r, CornerRadius::same(3), pal.well);
                self.paint(&p, r, &[(v, if muted[v] { colors[v].linear_multiply(0.28) } else { colors[v] })], 1);
                if muted[v] {
                    mute_hatch(&p.with_clip_rect(r), r);
                }
            }
        } else {
            p.rect_filled(rect, CornerRadius::same(3), pal.well);
            let on: Vec<_> = (0..n).filter(|&v| !muted[v]).map(|v| (v, colors[v])).collect();
            self.paint(&p, rect, &on, if layout == SpectrumLayout::Split { n } else { 1 });
        }
        resp
    }

    /// `levels` as a curve per channel over one box, each point at the middle of its share of the
    /// width, a muted channel left out. `marks` are lines up the box: where along it, 0..=1, and a
    /// label, or "" for none. `rows` are lines across it, at a level, 0..=1, with a label or "".
    #[allow(clippy::too_many_arguments)]
    pub fn show_curve(&mut self, ui: &mut Ui, pal: &Palette, levels: &[Vec<f32>], colors: &[Color32], muted: &[bool], marks: &[(f32, &str)],
                      rows: &[(f32, &str)]) -> Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::click());
        if self.step(levels, ui.input(|i| i.stable_dt).min(0.1)) {
            ui.ctx().request_repaint();
        }
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, CornerRadius::same(3), pal.well);
        let mark_x = |x: f32| (rect.left() + x * rect.width()).round();
        for &(x, _) in marks {
            p.vline(mark_x(x), rect.y_range(), Stroke::new(1.0, Color32::from_white_alpha(16)));
        }
        // where a level stands, the one mapping the curve and the rows share
        let level_y = |l: f32| rect.bottom() + 1.0 - l * (rect.height() - 4.0);
        for &(l, _) in rows {
            p.hline(rect.x_range(), level_y(l).round(), Stroke::new(1.0, Color32::from_white_alpha(12)));
        }
        let on: Vec<usize> = (0..levels.len()).filter(|&v| !muted[v]).collect();
        // A level of 0 stands just under the box, so a channel with nothing draws nothing.
        let line = |v: usize| -> Vec<egui::Pos2> {
            let n = self.bars[v].len() as f32;
            self.bars[v].iter().enumerate()
                .map(|(i, b)| pos2(rect.left() + (i as f32 + 0.5) / n * rect.width(), level_y(b.level)))
                .collect()
        };
        for &v in &on {
            let mut fill = Mesh::default();
            let shade = colors[v].linear_multiply(0.16);
            for (i, q) in line(v).into_iter().enumerate() {
                fill.colored_vertex(q, shade);
                fill.colored_vertex(pos2(q.x, rect.bottom()), shade);
                if i > 0 {
                    let k = i as u32 * 2;
                    fill.add_triangle(k - 2, k - 1, k);
                    fill.add_triangle(k - 1, k, k + 1);
                }
            }
            p.add(fill);
        }
        for &v in &on {
            p.add(Shape::line(line(v), Stroke::new(1.5, colors[v])));
        }
        for &(x, label) in marks.iter().filter(|m| !m.1.is_empty()) {
            p.text(pos2(mark_x(x) + 3.0, rect.bottom() - 2.0), egui::Align2::LEFT_BOTTOM, label, crate::prop(9.0), pal.text_dim);
        }
        // under its line, where the box has room for it
        for &(l, label) in rows.iter().filter(|r| !r.1.is_empty()) {
            let g = p.layout_no_wrap(label.to_string(), crate::prop(9.0), pal.text_dim);
            let top = level_y(l).round() + 1.0;
            if top + g.size().y <= rect.bottom() {
                p.galley(pos2(rect.left() + 3.0, top), g, pal.text_dim);
            }
        }
        resp
    }
}

