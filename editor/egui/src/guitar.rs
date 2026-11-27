//! The ARP pickers' Guitar view: an arpeggio's notes as the chord a chord chart draws for them, on
//! the six strings of a guitar in standard tuning.

/// The open strings, low E to high E, in semitones from a C.
const OPEN: [i32; 6] = [4, 9, 14, 19, 23, 28];

/// A chord shape: each string's fret, low E first, or None where the string is not played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape(pub [Option<u8>; 6]);

impl Shape {
    /// The fret a chart's top row stands for: 1, under the nut, wherever the shape fits the four
    /// frets from it, else its lowest fretted one.
    pub fn first_fret(&self) -> u8 {
        let fretted = self.0.iter().flatten().copied().filter(|&f| f > 0);
        if fretted.clone().all(|f| f <= 4) { 1 } else { fretted.min().unwrap_or(1) }
    }

    /// The index finger laid across the lowest fret, where the shape has more fretted notes than
    /// four fingers: the fret, and the strings it runs from and to.
    pub fn barre(&self) -> Option<(u8, usize, usize)> {
        fingers(&self.0).and_then(|f| f.1)
    }
}

/// The fingers a shape takes, and the index's barre where it needs one; None where four fingers
/// cannot hold it. Up to four notes, a finger each. Past four, the index lies across the lowest
/// fret from the first string fretted there to the last -- every string between fretted, none
/// open past its end on the high side, which the base of the finger would stop, and the notes
/// beside it all on one side, or the hand crosses it -- and above it a finger takes each run of
/// neighbouring strings on one fret, held flat across them. Two notes on the lowest fret with an
/// open string between them take two fingers arched over it, which leaves a hand no finger for
/// a note between them higher up, nor four notes in all.
fn fingers(frets: &[Option<u8>; 6]) -> Option<(usize, Option<(u8, usize, usize)>)> {
    let fretted = |s: usize| frets[s].is_some_and(|f| f > 0);
    let n = (0..6).filter(|&s| fretted(s)).count();
    let Some(low) = frets.iter().flatten().copied().filter(|&f| f > 0).min() else { return Some((0, None)) };
    let on = |s: &usize| frets[*s] == Some(low);
    let (a, b) = ((0..6).find(on)?, (0..6).rev().find(on)?);
    if (a..b).any(|s| frets[s] == Some(0)) && (n >= 4 || (a..b).any(|s| frets[s].is_some_and(|f| f > low))) {
        return None;
    }
    if n <= 4 {
        return Some((n, None));
    }
    let beside = |r: std::ops::Range<usize>| r.into_iter().any(fretted);
    if a == b || !(a..=b).all(fretted) || (b + 1..6).any(|s| frets[s] == Some(0)) || (beside(0..a) && beside(b + 1..6)) {
        return None;
    }
    let (mut runs, mut prev) = (0, None);
    for s in 0..6 {
        let f = frets[s].filter(|&f| f > low);
        if f.is_some() && f != prev {
            runs += 1;
        }
        prev = f;
    }
    (runs < 4).then_some((1 + runs, Some((low, a, b))))
}

/// The shape a chord chart would draw for an arpeggio's notes, in semitones from a C, played from
/// `root`: every pitch the notes hold -- a seventh's fifth may be left out, as charts leave it --
/// with the root in the bass where the arpeggio plays it, else its lowest note, in the lowest
/// position four fingers can play. None where no shape holds them.
pub fn shape(notes: &[i32], root: i32) -> Option<Shape> {
    let pc = |n: i32| n.rem_euclid(12);
    let want = notes.iter().fold(0u16, |m, &n| m | 1 << pc(n));
    let bass = if want & 1 << pc(root) != 0 { pc(root) } else { pc(*notes.iter().min()?) };
    // a picker asks for each of its entries on every pass it draws, and a search takes a fifth of
    // a millisecond optimised
    thread_local!(static FOUND: std::cell::RefCell<std::collections::HashMap<(u16, i32), Option<Shape>>> = Default::default());
    FOUND.with(|f| *f.borrow_mut().entry((want, bass)).or_insert_with(|| search(want, bass)))
}

/// The cheapest shape (`cost`) holding the pitches in `want`, a bit each from C, over `bass`.
fn search(want: u16, bass: i32) -> Option<Shape> {
    let pc = |n: i32| n.rem_euclid(12);
    let mut best: Option<(u32, Shape)> = None;
    // A hand's four frets at a time, from the first: each string unplayed, open, or on a fret
    // among the four that plays one of the notes.
    for low in 1..=12u8 {
        let opts: [Vec<Option<u8>>; 6] = std::array::from_fn(|s| {
            std::iter::once(None)
                .chain(std::iter::once(0).chain(low..low + 4).filter(|&f| want & 1 << pc(OPEN[s] + f as i32) != 0).map(Some))
                .collect()
        });
        let mut at = [0usize; 6];
        'all: loop {
            let frets: [Option<u8>; 6] = std::array::from_fn(|s| opts[s][at[s]]);
            // each shape once, under the window its lowest fretted fret opens
            let first = frets.iter().flatten().copied().filter(|&f| f > 0).min().unwrap_or(1);
            if let Some(c) = cost(&frets, want, bass).filter(|_| first == low) {
                if best.is_none_or(|(b, _)| c < b) {
                    best = Some((c, Shape(frets)));
                }
            }
            let mut s = 0;
            loop {
                at[s] += 1;
                if at[s] < opts[s].len() {
                    break;
                }
                at[s] = 0;
                s += 1;
                if s == 6 {
                    break 'all;
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// What a shape costs to read and to play, the lowest the one a chart draws: the bass, then
/// strings left out under it, past it and between, the position, the fingers and the stretch.
/// None for one that misses a note it may not, or that four fingers cannot hold.
fn cost(frets: &[Option<u8>; 6], want: u16, bass: i32) -> Option<u32> {
    let pc = |n: i32| n.rem_euclid(12);
    let fifth = if want.count_ones() >= 4 { want & 1 << pc(bass + 7) } else { 0 };
    let sounds: Vec<(usize, i32)> = (0..6).filter_map(|s| frets[s].map(|f| (s, OPEN[s] + f as i32))).collect();
    let (first, last) = (sounds.first()?.0, sounds.last()?.0);
    let held = sounds.iter().fold(0u16, |m, &(_, n)| m | 1 << pc(n));
    if want & !held & !fifth != 0 {
        return None;
    }
    let fretted = frets.iter().flatten().copied().filter(|&f| f > 0);
    let (low, top) = (fretted.clone().min().unwrap_or(0), fretted.max().unwrap_or(0));
    // open strings ring under a hand at the nut: its first finger on the first fret or the
    // second, or none past the third
    if low > 2 && top > 3 && frets.contains(&Some(0)) {
        return None;
    }
    let (n, _) = fingers(frets)?;
    let bass_off = pc(sounds.iter().map(|x| x.1).min()?) != bass;
    let gaps = (first..=last).filter(|&s| frets[s].is_none()).count();
    // a chord fills the strings above its bass, four of them at the least; a fifth or an octave
    // is played on two or three
    let chord = want.count_ones() >= 3;
    let past = if chord { 5 - last } else { 0 };
    let thin = chord && sounds.len() < 4;
    // Weighed so the shapes charts draw come first: the bass off its note outweighs everything, a
    // string left out under the bass or past the top costs about two fingers, one between sounding
    // strings five, a chord on fewer than four strings two and a half, and each fret of the
    // position and of the stretch three quarters of one; a fifth left out only breaks a tie.
    Some(100 * bass_off as u32 + (want & !held != 0) as u32 + 7 * first as u32 + 8 * past as u32 + 10 * thin as u32
         + 20 * gaps as u32 + 3 * top as u32 + 4 * n as u32 + 3 * (top - low) as u32)
}

