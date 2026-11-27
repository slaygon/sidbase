//! Clips as text: what the timeline's copy puts on the system clipboard, for a paste into another
//! song or a message to a co-author. JSON, a line a clip, as the song file has a line a pattern.
//!
//! A plain copy holds the clips alone: their notes keep their instrument numbers, and the commands
//! and glides that name the song's curves, arpeggios, programs or speed-table rows are left out,
//! since in another song those numbers name something else. A copy with what the clips use holds
//! those instruments, curves and rows as well, and a paste reuses whatever the song has that is
//! the same and adds the rest, renumbering the clips to match.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::cmds;
use crate::song::{ClipInst, InstrData, Lane, Song, ARP_SLOT, LANE_SLOTS, NUM_INSTRUMENTS, SAVE_VERSION, SLOT_NAMES, VIB_SLOT};

// Written in every copy and checked on reading, as the instrument file's version is: a copy from a
// newer build is refused rather than half-read.
const SIDCLIPS_VERSION: u32 = 1;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CopiedClip {
    /// voices below the uppermost copied clip's
    pub voice: usize,
    /// steps after the earliest copied clip's start
    pub start: u32,
    #[serde(default)]
    pub transpose: u8,
    #[serde(default)]
    pub name: String,
    /// what the clip plays, 4 bytes a step as the song file's patterns have them
    pub steps: Vec<u8>,
    /// its command lane, 3 bytes a step as the song file's have them; empty for none
    #[serde(default)]
    pub cmds: Vec<u8>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CopiedInstr {
    pub number: u8,
    #[serde(flatten)]
    pub data: InstrData,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CopiedLane {
    pub number: u16,
    /// the instrument slot the program serves (`LANE_SLOTS`), as the command naming it says
    pub slot: u8,
    #[serde(flatten)]
    pub lane: Lane,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CopiedSpeed {
    pub number: u8,
    pub speed: [u8; 2],
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Clips {
    pub sidclips: u32,
    /// the numbering of the commands (`song::SAVE_VERSION`, `cmds::upgrade`)
    pub version: u32,
    pub clips: Vec<CopiedClip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instruments: Vec<CopiedInstr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lanes: Vec<CopiedLane>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<CopiedSpeed>,
}

// What one of a step's commands names in the song's tables, by the byte of its three holding the
// number: a program in the lane pool, with the slot it serves, or a speed-table row (1-based).
enum Names {
    Lane(usize, usize),
    Speed(usize),
}

fn names(op: &[u8]) -> Option<Names> {
    let n = match op[0] {
        cmds::VIBRATO => Names::Lane(1, VIB_SLOT),
        cmds::ARP => Names::Lane(1, ARP_SLOT),
        // its first operand is the program it re-points: 1 wave, 2 pulse, 3 filter, as the slots
        cmds::RPT => Names::Lane(2, op[1] as usize),
        cmds::FX => Names::Speed(2),
        _ => return None,
    };
    let at = match n {
        Names::Lane(at, _) | Names::Speed(at) => at,
    };
    // 0 names nothing: no curve, the empty arpeggio, a program stopped
    (op[at] != 0).then_some(n)
}

// A step whose glide byte is a speed-table row (control bit $20), and that row.
fn glide_speed(st: &[u8]) -> Option<u8> {
    (st[1] & 0x20 != 0 && st[3] != 0).then_some(st[3])
}

fn played_note(st: &[u8]) -> bool {
    (1..0x60).contains(&st[0])
}

/// The text for `clips` of `song`, each with its voice: plain, or `with` the instruments, programs
/// and speed-table rows they use.
pub fn clips_text(song: &Song, clips: &[(usize, ClipInst)], with: bool) -> String {
    let top = clips.iter().map(|c| c.0).min().unwrap_or(0);
    let first = clips.iter().map(|c| c.1.start).min().unwrap_or(0);
    let mut out = Clips { sidclips: SIDCLIPS_VERSION, version: SAVE_VERSION, clips: Vec::new(), instruments: Vec::new(),
                          lanes: Vec::new(), speeds: Vec::new() };
    for (v, c) in clips {
        if c.seq as usize >= song.pool.len() {
            continue;
        }
        let (mut steps, mut ops) = song.clip_content(c);
        if !with {
            for st in steps.chunks_exact_mut(4) {
                if glide_speed(st).is_some() {
                    st[1] &= !0x30;
                    st[3] = 0;
                }
            }
            for op in ops.chunks_exact_mut(3) {
                if names(op).is_some() {
                    op.fill(0);
                }
            }
        }
        out.clips.push(CopiedClip { voice: v - top, start: c.start - first, transpose: c.transpose, name: c.name.clone(),
                                    steps, cmds: ops });
    }
    if with {
        let (mut instrs, mut lanes, mut speeds) = (BTreeSet::new(), BTreeMap::new(), BTreeSet::new());
        for c in &out.clips {
            for st in c.steps.chunks_exact(4) {
                if played_note(st) {
                    instrs.insert(st[2]);
                }
                speeds.extend(glide_speed(st));
            }
            for op in c.cmds.chunks_exact(3) {
                match names(op) {
                    Some(Names::Lane(at, slot)) => {
                        lanes.insert(op[at] as u16, slot as u8);
                    }
                    Some(Names::Speed(at)) => {
                        speeds.insert(op[at]);
                    }
                    None => {}
                }
            }
        }
        out.instruments = instrs.into_iter()
            .filter_map(|i| song.instr_data(i as usize).map(|data| CopiedInstr { number: i, data }))
            .collect();
        out.lanes = lanes.into_iter()
            .filter_map(|(k, slot)| song.lanes.get(k as usize).map(|l| CopiedLane { number: k, slot, lane: l.clone() }))
            .collect();
        out.speeds = speeds.into_iter()
            .filter_map(|k| song.speeds.get(k as usize - 1).map(|&speed| CopiedSpeed { number: k, speed }))
            .collect();
    }
    pretty(&out)
}

// A line a clip, an instrument, a program and a row, the clip's steps and commands on lines of
// their own.
fn pretty(c: &Clips) -> String {
    fn j<T: serde::Serialize + ?Sized>(v: &T) -> String {
        serde_json::to_string(v).unwrap_or_else(|_| "null".into())
    }
    let list = |rows: Vec<String>| format!("[\n{}\n  ]", rows.join(",\n"));
    let mut s = format!("{{\n  \"sidclips\": {},\n  \"version\": {},\n", c.sidclips, c.version);
    let clips = c.clips.iter().map(|k| {
        format!("    {{\"voice\": {}, \"start\": {}, \"transpose\": {}, \"name\": {},\n     \"steps\": {},\n     \"cmds\": {}}}",
                k.voice, k.start, k.transpose, j(&k.name), j(&k.steps), j(&k.cmds))
    }).collect();
    s += &format!("  \"clips\": {}", list(clips));
    if !c.instruments.is_empty() {
        s += &format!(",\n  \"instruments\": {}", list(c.instruments.iter().map(|x| format!("    {}", j(x))).collect()));
    }
    if !c.lanes.is_empty() {
        s += &format!(",\n  \"lanes\": {}", list(c.lanes.iter().map(|x| format!("    {}", j(x))).collect()));
    }
    if !c.speeds.is_empty() {
        s += &format!(",\n  \"speeds\": {}", list(c.speeds.iter().map(|x| format!("    {}", j(x))).collect()));
    }
    s + "\n}\n"
}

/// The clips a pasted text holds, its commands in this build's numbering: None when it is no copy
/// of clips at all, so a paste can take it for whatever else it is; an Err saying why one cannot be
/// taken. A chat's ``` fence around it is taken off.
pub fn read_clips(text: &str) -> Option<Result<Clips, String>> {
    let t = text.trim();
    let t = t.strip_prefix("```json").or_else(|| t.strip_prefix("```")).unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t).trim();
    let v: serde_json::Value = match serde_json::from_str(t) {
        Ok(v) => v,
        // a copy of clips cut short, its last lines missing
        Err(e) if e.is_eof() && t.starts_with('{') && t.contains("\"sidclips\"") => {
            return Some(Err("the text stops before the clips do, its last lines missing".into()));
        }
        Err(_) => return None,
    };
    v.get("sidclips")?;
    Some(check(v))
}

fn check(v: serde_json::Value) -> Result<Clips, String> {
    let mut c: Clips = serde_json::from_value(v).map_err(|e| format!("damaged clips: {e}"))?;
    if c.sidclips > SIDCLIPS_VERSION || c.version > SAVE_VERSION {
        return Err("clips copied from a newer SIDbase; update this one to paste them".into());
    }
    if c.clips.is_empty() {
        return Err("the text holds no clips".into());
    }
    for k in &c.clips {
        let n = k.steps.len() / 4;
        if k.steps.is_empty() || k.steps.len() % 4 != 0 || (!k.cmds.is_empty() && k.cmds.len() != n * 3) || k.voice > 2 {
            return Err("damaged clips: a clip's steps, commands or voice are not what a clip can hold".into());
        }
    }
    for i in &c.instruments {
        if let Some(why) = i.data.refusal() {
            return Err(format!("instrument {:02X}: {why}", i.number));
        }
    }
    for l in &c.lanes {
        let s = l.slot as usize;
        if s >= LANE_SLOTS {
            return Err("damaged clips: a program for no instrument slot".into());
        }
        if let Some(why) = l.lane.slot_refusal(s) {
            return Err(format!("the {} program {}: {why}", SLOT_NAMES[s], l.number));
        }
    }
    // an older copy's commands in this build's numbering; one that left the set goes
    for k in &mut c.clips {
        for op in k.cmds.chunks_exact_mut(3) {
            if op[0] != 0 {
                match cmds::upgrade(op[0], c.version) {
                    Some(t) => op[0] = t,
                    None => op.fill(0),
                }
            }
        }
    }
    c.version = SAVE_VERSION;
    Ok(c)
}

// Two instruments that sound the same: alike in everything but their names and their programs'.
fn same_sound(a: &InstrData, b: &InstrData) -> bool {
    let bare = |d: &InstrData| {
        let mut d = d.clone();
        d.name.clear();
        d.lanes.iter_mut().flatten().for_each(|l| l.name.clear());
        serde_json::to_value(&d).ok()
    };
    bare(a) == bare(b)
}

fn same_lane(a: &Lane, b: &Lane) -> bool {
    let bare = |l: &Lane| serde_json::to_value(Lane { name: String::new(), ..l.clone() }).ok();
    bare(a) == bare(b)
}

// Two command lanes alike over `n` steps, an empty one being all "no command".
fn same_cmds(a: &[u8], b: &[u8], n: usize) -> bool {
    let fill = |x: &[u8]| x.iter().copied().chain(std::iter::repeat(0)).take(n * 3).collect::<Vec<u8>>();
    a.len() <= n * 3 && b.len() <= n * 3 && fill(a) == fill(b)
}

/// Take clips `c` into `song`: its instruments, programs and speed-table rows -- reusing what the
/// song has the same, adding the rest -- and a pattern for each clip, the clip's references
/// renumbered to match. The clips come back to be placed, each with its voice and start against
/// the first's. `share`: a clip whose steps and commands a pattern of the song already holds plays
/// that pattern, as a pasted clip shares its pattern until it is edited. Nothing changes on an Err.
pub fn take(song: &mut Song, c: &Clips, share: bool) -> Result<Vec<(usize, ClipInst)>, String> {
    let mut s = song.clone();
    let have = |s: &Song, d: &InstrData| (0..s.names.len()).find(|&j| s.instr_data(j).is_some_and(|x| same_sound(&x, d)));
    let new = c.instruments.iter().filter(|i| have(&s, &i.data).is_none()).count();
    let room = NUM_INSTRUMENTS.saturating_sub(s.names.len());
    if new > room {
        return Err(format!("the clips play {new} instrument(s) this song does not have, and it has room for {room} more"));
    }
    let mut imap = HashMap::new();
    for i in &c.instruments {
        let j = match have(&s, &i.data) {
            Some(j) => j,
            None => {
                let j = s.names.len();
                s.put_instr(j, &i.data)?;
                j
            }
        };
        imap.insert(i.number, j as u8);
    }
    let mut lmap = HashMap::new();
    for l in &c.lanes {
        let lane = s.lane_in(l.slot as usize, &l.lane);
        let k = match (1..s.lanes.len()).find(|&k| same_lane(&s.lanes[k], &lane)) {
            Some(k) => k,
            None => {
                s.lanes.push(lane);
                s.lanes.len() - 1
            }
        };
        // a command names its program in a byte
        let k = u8::try_from(k).map_err(|_| "the song has more programs than a command can name".to_string())?;
        lmap.insert(l.number, k);
    }
    let mut smap = HashMap::new();
    for r in &c.speeds {
        let k = match s.speeds.iter().position(|x| *x == r.speed) {
            Some(k) => k,
            None => {
                s.speeds.push(r.speed);
                s.speeds.len() - 1
            }
        };
        let k = u8::try_from(k + 1).map_err(|_| "the song's speed table is full".to_string())?;
        smap.insert(r.number, k);
    }
    let mut out = Vec::with_capacity(c.clips.len());
    for k in &c.clips {
        let (mut steps, mut ops) = (k.steps.clone(), k.cmds.clone());
        for st in steps.chunks_exact_mut(4) {
            if played_note(st) {
                if let Some(&j) = imap.get(&st[2]) {
                    st[2] = j;
                }
            }
            if let Some(&r) = glide_speed(st).and_then(|r| smap.get(&r)) {
                st[3] = r;
            }
        }
        for op in ops.chunks_exact_mut(3) {
            match names(op) {
                Some(Names::Lane(at, _)) => {
                    if let Some(&l) = lmap.get(&(op[at] as u16)) {
                        op[at] = l;
                    }
                }
                Some(Names::Speed(at)) => {
                    if let Some(&r) = smap.get(&op[at]) {
                        op[at] = r;
                    }
                }
                None => {}
            }
        }
        let n = steps.len() / 4;
        let found = share.then(|| (0..s.pool.len()).find(|&q| s.pool[q] == steps && same_cmds(&s.cmds[q], &ops, n))).flatten();
        let seq = match found {
            Some(q) => q,
            None => {
                if s.pool.len() >= 256 {
                    return Err("the song holds the notes of 256 clips, the most it can".into());
                }
                s.pool.push(steps);
                s.cmds.push(ops);
                s.pool.len() - 1
            }
        };
        out.push((k.voice, ClipInst { start: k.start, transpose: k.transpose, seq: seq as u8, name: k.name.clone(), offset: 0, len: 0 }));
    }
    *song = s;
    Ok(out)
}

