//! GLIDE_FUSED: the glide rule and the 1.7 vibrato rule run together, frame by frame, into one
//! curve per glide note that the player's fx 5 walks in the vibrato offset -- the ramp as a
//! stepping state (`Vib17`), the glide (`Glide`), the composite offset and the per-voice
//! simulation (`VoiceSim`). The simulation runs two machines: the reference (`today_*`), the
//! glide and the ramp each stepping by its own rule, which is what the fused curve has to
//! reproduce; and the ungated twin (`reg_*`), which follows what the player's register holds.

use super::curve::Row;

/// The 1.7 ramp as a stepping state with the instrument's parameters read per step, exactly
/// as CensorEd 1.7's ramp routine reads its columns. `live` false = amplitude 0: no ramp, the
/// offset stays 0.
#[derive(Clone)]
pub struct Vib17 {
    lo: u8,
    hi: u8,
    dr: u8,
    sp: u8,
    pub dl: u8,
    amp: u8,
    ampb: u8,
    cap: u8,
    park: u8,
    vinc: u8,
    live: bool,
}

impl Vib17 {
    pub fn new(b16: u8, b17: u8, b18: u8) -> Vib17 {
        let mut v = Vib17 { lo: 0, hi: 0, dr: 1, sp: if b17 != 0 { 0 } else { b16 & 0xf0 }, dl: b17.wrapping_sub(1),
                            amp: 0, ampb: 0, cap: 0, park: 0, vinc: 0, live: (b16 & 0x0f) != 0 };
        v.params(b16, b18);
        v
    }

    pub fn params(&mut self, b16: u8, b18: u8) {
        self.amp = (b16 << 4) & 0xff;
        self.ampb = !(b16 << 4) & 0xff;
        self.cap = b16;
        self.park = b16 & 0xf0;
        self.vinc = b18;
    }

    pub fn key(&self) -> (u8, u8, u8, u8, u8, u8, u8) {
        (self.lo, self.hi, self.dr, self.sp, self.dl, self.amp, self.vinc)
    }

    pub fn value(&self) -> i64 {
        let o = ((self.hi as u32) << 8) | self.lo as u32;
        if o & 0x8000 != 0 { o as i64 - 0x10000 } else { o as i64 }
    }

    pub fn step(&mut self) {
        if !self.live {
            return;
        }
        let (mut lo, mut hi, mut sp) = (self.lo, self.hi, self.sp);
        if self.dl != 0 {
            self.dl -= 1;
            return;
        }
        if self.dr != 0 {
            let mut ramp = true;
            if sp != 0 {
                let v = lo as u32 + sp as u32;
                lo = (v & 0xff) as u8;
                if v > 0xff {
                    hi = hi.wrapping_add(1);
                }
                if hi & 0x80 != 0 {
                    ramp = false;
                } else if lo < self.amp {
                    ramp = false;
                } else {
                    self.dr = 0;
                }
            }
            if ramp {
                sp = sp.wrapping_add(self.vinc);
                if sp == 0 || sp >= self.cap {
                    sp = self.park;
                }
            }
        } else {
            let v = lo as i32 - sp as i32;
            lo = (v & 0xff) as u8;
            if v < 0 {
                hi = hi.wrapping_sub(1);
            }
            if hi & 0x80 != 0 && lo.wrapping_sub(self.ampb) >= lo {
                self.dr = 1;
            }
        }
        self.lo = lo;
        self.hi = hi;
        self.sp = sp;
    }
}

/// The reference glide state per voice: the accumulator, the target distance, the direction,
/// the rate, and the three notes.
#[derive(Clone)]
pub struct Glide {
    pub acc: u32,
    pub tgt: u32,
    pub dir: u8,
    pub rate: u32,
    pub target_note: Option<u8>,
    pub base_note: Option<u8>,
    pub arrived: bool,
    new: Option<u8>,
}

impl Glide {
    pub fn new() -> Glide {
        Glide { acc: 0, tgt: 0, dir: 0, rate: 0, target_note: None, base_note: None, arrived: true, new: None }
    }

    pub fn key(&self) -> (u32, u32, u8, u32, Option<u8>, Option<u8>) {
        (self.acc, self.tgt, self.dir, self.rate, self.target_note, self.base_note)
    }

    /// The glide's setup: direction and distance against base_note; the accumulator cleared;
    /// base_note := new. target_note (the write base) is untouched.
    pub fn setup(&mut self, new_note: u8, rate: u32, ftab: &[u32]) {
        let old = self.base_note.unwrap_or(new_note);
        let (hi_n, lo_n) = if new_note >= old {
            self.dir = 0;
            (new_note, old)
        } else {
            self.dir = 1;
            (old, new_note)
        };
        let (fh, fl) = (ftab[hi_n.min(95) as usize], ftab[lo_n.min(95) as usize]);
        self.tgt = (fh.wrapping_sub(fl)) & 0xffff;
        self.acc = 0;
        self.rate = rate;
        self.base_note = Some(new_note);
        self.arrived = rate == 0;   // rate 0 is a plain write
        self.new = Some(new_note);
    }

    /// One step of a running glide. True on the arrival frame.
    pub fn step(&mut self) -> bool {
        if self.arrived {
            return false;
        }
        self.acc = (self.acc + self.rate) & 0xffff;
        let (ah, al, th, tl) = (self.acc >> 8, self.acc & 0xff, self.tgt >> 8, self.tgt & 0xff);
        if ah > th || (ah == th && al >= tl) {
            self.arrived = true;
            self.rate = 0;
            self.acc = 0;
            self.tgt = 0;
            self.target_note = self.new;
            return true;
        }
        false
    }
}

/// The offset the player must hold, relative to freq[v_note], to reproduce the reference write
/// this frame: freq[target_note] +/- (vib + acc) while sliding (the down-glide mirrors the
/// vibrato), freq[target_note] + vib otherwise.
pub fn composite(vib: Option<&Vib17>, gl: &Glide, ftab: &[u32], v_note: u8) -> i64 {
    let base = match gl.target_note {
        Some(t) => ftab[t.min(95) as usize] as i64 - ftab[v_note.min(95) as usize] as i64,
        None => 0,
    };
    let v = vib.map_or(0, |x| x.value());
    if gl.arrived {
        return base + v;
    }
    if gl.dir == 0 {
        base + v + gl.acc as i64
    } else {
        base - v - gl.acc as i64
    }
}

/// A glide's fused curve, its rows and the one they loop to, or None where it went to the chain.
pub type Fused = Option<(Vec<Row>, usize, FusedInfo)>;

#[derive(Clone, Debug)]
pub struct FusedInfo {
    pub frames: usize,
    pub loop_at: usize,
    pub arrival: Option<usize>,
    pub reg_offset: i64,
    pub first: i64,
}

/// One voice of the reference machine, in its frames, with the ungated twin the player's
/// register follows. Drive it with `plain`/`tie`/`gateoff`/`glide` at event frames;
/// `fused_curve` at a glide trigger returns the rows the packer emits (or `None`).
pub struct VoiceSim<'a> {
    ftab: &'a [u32],
    rec: &'a [u8],
    frame: usize,
    today_vib: Option<Vib17>,
    reg_vib: Option<Vib17>,
    today_gl: Glide,
    reg_gl: Glide,
    pub v_note: Option<u8>,
    seed: std::collections::HashSet<usize>,
    stall: std::collections::HashSet<usize>,
    ins: Option<u8>,
    reg_before: Option<Glide>,
    prev_vnote: Option<u8>,
    glide_note: Option<u8>,
    pub log: Vec<(usize, String)>,
}

impl<'a> VoiceSim<'a> {
    pub fn new(ftab: &'a [u32], rec: &'a [u8]) -> VoiceSim<'a> {
        VoiceSim {
            ftab, rec, frame: 0, today_vib: None, reg_vib: None, today_gl: Glide::new(), reg_gl: Glide::new(),
            v_note: None, seed: Default::default(), stall: Default::default(), ins: None,
            reg_before: None, prev_vnote: None, glide_note: None, log: Vec::new(),
        }
    }

    fn ins_bytes(&self, ins: u8) -> (u8, u8, u8) {
        let b = ins as usize * 19;
        (self.rec[b + 16], self.rec[b + 17], self.rec[b + 18])
    }

    /// Step both machines from the current frame to `to` (exclusive of `to`).
    pub fn advance(&mut self, to: usize) {
        while self.frame < to {
            let f = self.frame;
            if !self.seed.contains(&f) {
                if !self.stall.contains(&f) {
                    if let Some(v) = self.today_vib.as_mut() {
                        v.step();
                    }
                    self.today_gl.step();
                }
                if let Some(v) = self.reg_vib.as_mut() {
                    v.step();
                }
                self.reg_gl.step();
            }
            self.frame = f + 1;
        }
    }

    /// A plain note fired at `frame` (the reference's T; the player's init is T-1).
    pub fn plain(&mut self, frame: usize, note: u8, ins: u8) {
        self.advance(frame);
        let (b16, b17, b18) = self.ins_bytes(ins);
        self.today_vib = Some(Vib17::new(b16, b17, b18));
        self.reg_vib = Some(Vib17::new(b16, b17, b18));
        self.today_gl = Glide::new();
        self.reg_gl = Glide::new();
        for g in [&mut self.today_gl, &mut self.reg_gl] {
            g.target_note = Some(note);
            g.base_note = Some(note);
        }
        self.v_note = Some(note);
        self.seed.insert(frame);
        self.ins = Some(ins);
        self.log.push((frame, format!("plain {note} ins {ins}")));
    }

    pub fn tie(&mut self, frame: usize, note: u8, ins: u8) {
        self.advance(frame);
        for g in [&mut self.today_gl, &mut self.reg_gl] {
            g.target_note = Some(note);   // a tie: old_note/target_note := cur_note
            g.base_note = Some(note);
            g.arrived = true;
        }
        self.v_note = Some(note);
        if self.ins.map_or(false, |i| i != ins) {
            self.switch(ins);
        }
        self.stall.insert(frame);         // a tie is a trigger: the fire pulse holds the slot
    }

    pub fn gateoff(&mut self, frame: usize) {
        self.advance(frame);
        self.stall.insert(frame);         // the voice body is skipped that tick
    }

    fn switch(&mut self, ins: u8) {
        let (b16, _b17, b18) = self.ins_bytes(ins);
        for v in [self.today_vib.as_mut(), self.reg_vib.as_mut()].into_iter().flatten() {
            v.params(b16, b18);
        }
        self.ins = Some(ins);
    }

    /// A glide fired at the reference's frame Tg: sets up the reference state (and the twin's);
    /// the caller decides whether the note is fused (then `fused_curve`) or chained.
    pub fn glide(&mut self, frame: usize, note: u8, ins: u8, rate: u32) {
        self.advance(frame);
        self.reg_before = Some(self.reg_gl.clone());
        self.prev_vnote = self.v_note;
        if self.ins.map_or(false, |i| i != ins) {
            self.switch(ins);             // the playing instrument moves
        }
        let ftab = self.ftab;
        self.today_gl.setup(note, rate, ftab);
        self.reg_gl.setup(note, rate, ftab);
        self.stall.insert(frame);         // the fire frame: the reference ramp and acc stand still
        self.glide_note = Some(note);
    }

    /// The rows for the glide fired at `frame`: deltas of the composite offset, relative to
    /// the new note, from the state the player's register holds on the frame before the
    /// tick, for every frame from Tg+1 until the state repeats; then a loop. `None` when the
    /// state never repeats within `max_frames`.
    pub fn fused_curve(&mut self, frame: usize, max_frames: usize) -> Fused {
        assert_eq!(self.frame, frame, "fused_curve at the glide's own frame");
        let new_note = self.glide_note.expect("a glide was set up");
        let mut rgl_before = self.reg_before.clone().unwrap_or_else(Glide::new);
        let prev_vnote = self.prev_vnote;
        let ftab = self.ftab;
        let tv0 = self.today_vib.clone();
        let fmt_v = |v: &Option<Vib17>| match v {
            Some(x) => (x.dl.to_string(), x.sp.to_string(), x.value().to_string()),
            None => ("None".into(), "None".into(), "None".into()),
        };
        {
            let (dl, sp, val) = fmt_v(&tv0);
            let (rdl, _, rval) = fmt_v(&self.reg_vib);
            self.log.push((frame, format!("glide -> {new_note}: before Tg step ref vib dl={dl} sp={sp} val={val} | reg vib dl={rdl} val={rval}")));
        }
        self.advance(frame + 1);
        {
            let (dl, _, val) = fmt_v(&self.today_vib);
            let (rdl, _, rval) = fmt_v(&self.reg_vib);
            self.log.push((frame, format!("after Tg step ref vib dl={dl} val={val} | reg dl={rdl} val={rval}")));
        }
        rgl_before.step();
        let mut reg_offset = match prev_vnote {
            Some(pv) => composite(self.reg_vib.as_ref(), &rgl_before, ftab, pv),
            None => 0,
        };
        // but the register is now read relative to the new note: rebase
        if let Some(pv) = prev_vnote {
            reg_offset += ftab[pv.min(95) as usize] as i64 - ftab[new_note.min(95) as usize] as i64;
        }
        // the reference machine from Tg+1 on
        let mut tv = self.today_vib.clone();
        let mut tg = self.today_gl.clone();
        let mut states: Vec<i64> = Vec::new();
        let mut seen: std::collections::HashMap<(Option<(u8, u8, u8, u8, u8, u8, u8)>, (u32, u32, u8, u32, Option<u8>, Option<u8>)), usize> =
            std::collections::HashMap::new();
        let mut loop_at: Option<usize> = None;
        let mut arrival: Option<usize> = None;
        while states.len() < max_frames {
            if let Some(v) = tv.as_mut() {
                v.step();
            }
            if tg.step() {
                arrival = Some(states.len());
            }
            let st = composite(tv.as_ref(), &tg, ftab, new_note);
            let key = (tv.as_ref().map(|v| v.key()), tg.key());
            if tg.arrived {
                if let Some(&at) = seen.get(&key) {
                    loop_at = Some(at);           // states[j] == states[loop_at]: the period closes
                    states.push(st);
                    break;
                }
                seen.insert(key, states.len());
            }
            states.push(st);
        }
        let loop_at = loop_at?;
        let mut deltas: Vec<i64> = Vec::with_capacity(states.len());
        let mut prev = reg_offset;
        for &x in &states {
            let d = (x - prev) & 0xffff;
            deltas.push(if d & 0x8000 != 0 { d - 0x10000 } else { d });
            prev = x;
        }
        let loop_at = loop_at + 1;
        let rle = |seq: &[i64]| -> Vec<Row> {
            let mut out: Vec<(i64, u32)> = Vec::new();
            for &x in seq {
                match out.last_mut() {
                    Some(last) if last.0 == x && last.1 < 0x7e => last.1 += 1,
                    _ => out.push((x, 1)),
                }
            }
            out.into_iter().map(|(x, n)| Row::Ramp { d: x as i32, n }).collect()
        };
        let head = rle(&deltas[..loop_at]);
        let body = rle(&deltas[loop_at..]);
        assert_eq!(deltas[loop_at..].iter().sum::<i64>(), 0, "fused loop does not close");
        let mut rows = head.clone();
        rows.extend(body);
        let first = states[0];
        self.log.push((frame, format!("states[0:6] rel new note = {:?}, reg_offset {}", &states[..states.len().min(6)], reg_offset)));
        let info = FusedInfo { frames: states.len(), loop_at, arrival, reg_offset, first };
        Some((rows, head.len(), info))
    }

    /// The player's register now follows the fused curve: the twin is the reference machine
    /// (ungated from here), and v_note is the new note.
    pub fn commit_fused(&mut self, new_note: u8) {
        self.reg_vib = self.today_vib.clone();
        self.reg_gl = self.today_gl.clone();
        self.v_note = Some(new_note);
    }

    /// The chain (fx 3): the twin is only used to seed a later fused glide's first row, so it
    /// follows the reference machine too.
    pub fn commit_chain(&mut self, new_note: u8) {
        self.reg_vib = self.today_vib.clone();
        self.reg_gl = self.today_gl.clone();
        self.v_note = Some(new_note);
    }
}
