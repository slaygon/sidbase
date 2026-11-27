//! A voice's level per frequency band, for the spectrum along the foot of the window.

use std::sync::OnceLock;

/// Samples a spectrum is taken over, at the scope chips' 44.1 kHz: 93 ms, about the shortest
/// that keeps a bass note within the bands around it.
pub const LEN: usize = 4096;
const RATE: f32 = 44100.0;
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 16000.0;
// A column's full height, as a sine's amplitude against full scale: one voice rarely passes a
// quarter of the output's range.
const TOP: f32 = 0.25;
// How far under TOP a column reaches. A warm chip's noise floor stays below it.
const RANGE_DB: f32 = 48.0;
/// The span a curve's levels run over as it ships, its floor and its top in dB of full scale: 72 dB
/// under about TOP, further than a column, since a line leaves the harmonics apart where a column
/// would only fill.
pub const CURVE_SPAN: (f32, f32) = (-84.0, -12.0);
const PIVOT_HZ: f32 = 1000.0;

struct Tables {
    window: Vec<f32>,
    gain: f32,
    twiddle: Vec<(f32, f32)>,
    reversed: Vec<usize>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let tau = std::f32::consts::TAU;
        // Blackman: its side lobes stand under the curve's range between the harmonics of a note
        // from about 80 Hz up, where Hann's fill them; its wider main lobe parts the harmonics of
        // the lowest bass notes less well.
        let window: Vec<f32> = (0..LEN)
            .map(|i| {
                let a = tau * i as f32 / LEN as f32;
                0.42 - 0.5 * a.cos() + 0.08 * (2.0 * a).cos()
            })
            .collect();
        // So that a sine reads its own amplitude, whatever the window takes off it.
        let gain = 2.0 / window.iter().sum::<f32>();
        let twiddle = (0..LEN / 2)
            .map(|k| {
                let a = tau * k as f32 / LEN as f32;
                (a.cos(), -a.sin())
            })
            .collect();
        let reversed = (0..LEN).map(|i| i.reverse_bits() >> (usize::BITS - LEN.trailing_zeros())).collect();
        Tables { window, gain, twiddle, reversed }
    })
}

fn fft(re: &mut [f32], im: &mut [f32], t: &Tables) {
    for (i, &j) in t.reversed.iter().enumerate() {
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= LEN {
        let (half, step) = (size / 2, LEN / size);
        for start in (0..LEN).step_by(size) {
            for k in 0..half {
                let (wr, wi) = t.twiddle[k * step];
                let (a, b) = (start + k, start + k + half);
                let (tr, ti) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                (re[a], im[a]) = (re[a] + tr, im[a] + ti);
            }
        }
        size *= 2;
    }
}

// Amplitude per bin against full scale, 0 Hz to half the rate, of the newest LEN samples.
fn magnitudes(pcm: &[i16]) -> Vec<f32> {
    let t = tables();
    let pcm = &pcm[pcm.len().saturating_sub(LEN)..];
    let (mut re, mut im) = (vec![0f32; LEN], vec![0f32; LEN]);
    let first = LEN - pcm.len();
    for (i, &s) in pcm.iter().enumerate() {
        re[first + i] = s as f32 / 32768.0 * t.window[first + i];
    }
    fft(&mut re, &mut im, t);
    (0..=LEN / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt() * t.gain).collect()
}

fn level(amplitude: f32, range_db: f32) -> f32 {
    if amplitude <= 0.0 {
        return 0.0;
    }
    ((20.0 * (amplitude / TOP).log10() + range_db) / range_db).clamp(0.0, 1.0)
}

// `amplitude` in `span`, its floor and top in dB of full scale: 0 at or under the floor, 1 at or over
// the top.
fn level_in(amplitude: f32, (floor, top): (f32, f32)) -> f32 {
    if amplitude <= 0.0 {
        return 0.0;
    }
    ((20.0 * amplitude.log10() - floor) / (top - floor)).clamp(0.0, 1.0)
}

/// `n` bands spaced evenly in pitch, each 0 (under what a column shows) to 1, of `pcm`
/// (oldest first, any length). A band reads its strongest bin, so a tone stands as tall in a
/// narrow band as in a wide one.
pub fn bands(pcm: &[i16], n: usize) -> Vec<f32> {
    let mag = magnitudes(pcm);
    (0..n).map(|b| level(span(&mag, b, n, |s| s.iter().copied().fold(0.0, f32::max)), RANGE_DB)).collect()
}

/// `n` points of a curve over the same span, each 0 to 1 within `span` (`CURVE_SPAN` as it ships,
/// further down than a column reaches). A point reads the mean power
/// under it of the bins joined by straight lines, so it moves on smoothly as it slides across
/// them, where a strongest bin would read noise higher the more bins a point covers: so white
/// noise stands flat, and a steady tone above a few kHz, its power shared over the bins, a few dB
/// low. `tilt` is dB an octave, turning about 1 kHz: at 3, pink noise stands flat. `smooth` then
/// averages the points around each under a bell as wide as that many octaves would be flat: a
/// note's harmonics run into one line, a steady tone into a rounded hump that reads lower still.
pub fn curve(pcm: &[i16], n: usize, tilt: f32, smooth: f32, span: (f32, f32)) -> Vec<f32> {
    let power: Vec<f64> = magnitudes(pcm).iter().map(|&m| (m as f64).powi(2)).collect();
    let mut sum = vec![0f64; power.len()];
    for k in 1..power.len() {
        sum[k] = sum[k - 1] + (power[k - 1] + power[k]) * 0.5;
    }
    // The power under the joined bins from 0 to `x` bins.
    let upto = |x: f64| {
        let k = (x as usize).min(power.len() - 2);
        let f = x - k as f64;
        sum[k] + power[k] * f + (power[k + 1] - power[k]) * f * f * 0.5
    };
    // The bell is (1 - u^2)^2 over `r` points each side, whose area is 16/15 of r. The points
    // stand evenly in pitch, so a fraction of an octave is the same number of them everywhere.
    let r = smooth as f64 * n as f64 / (HIGH_HZ / LOW_HZ).log2() as f64 * 15.0 / 16.0;
    let reach = r.ceil() as usize;
    let bell: Vec<f64> = (0..=2 * reach).map(|j| (1.0 - ((j as f64 - reach as f64) / r).powi(2)).max(0.0).powi(2)).collect();
    let whole: f64 = bell.iter().sum();
    // Each point's own, and the bell's reach of them past both ends.
    let edge: Vec<f64> = (0..=n + 2 * reach)
        .map(|j| LOW_HZ as f64 * (HIGH_HZ as f64 / LOW_HZ as f64).powf((j as f64 - reach as f64) / n as f64) * LEN as f64 / RATE as f64)
        .collect();
    // never under 0, which rounding can reach where nearly nothing stands under a point
    let own: Vec<f64> = edge.windows(2).map(|e| ((upto(e[1]) - upto(e[0])) / (e[1] - e[0])).max(0.0)).collect();
    (0..n)
        .map(|b| {
            let p = if reach == 0 { own[b] } else { own[b..].iter().zip(&bell).map(|(p, w)| p * w).sum::<f64>() / whole };
            let hz = LOW_HZ * (HIGH_HZ / LOW_HZ).powf((b as f32 + 0.5) / n as f32);
            level_in(p.sqrt() as f32 * 10f32.powf(tilt * (hz / PIVOT_HZ).log2() / 20.0), span)
        })
        .collect()
}

/// Where `hz` stands along the span `bands` and `curve` cover, 0 to 1.
pub fn position(hz: f32) -> f32 {
    (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()
}

// What band `b` of `n` reads of `mag`: `whole` of the bins it holds.
fn span(mag: &[f32], b: usize, n: usize, whole: impl Fn(&[f32]) -> f32) -> f32 {
    let edge = |i: usize| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(i as f32 / n as f32) * LEN as f32 / RATE;
    let (lo, hi) = (edge(b), edge(b + 1));
    let (first, past) = (lo.ceil() as usize, hi.ceil() as usize);
    if first < past {
        whole(&mag[first..past])
    } else {
        // The lowest bands are narrower than a bin.
        let x = (lo + hi) * 0.5;
        let k = x as usize;
        mag[k] + (mag[k + 1] - mag[k]) * (x - k as f32)
    }
}

