//! The host index: a packed stream position, inverted back into a coordinate the editor speaks.
//!
//! Per sequence, tick -> (the stream offset of the next event, the duration left, the sticky
//! instrument and duration). The player never reads it, so the export does not carry it: shipping
//! it would be bytes a composer pays for nothing. It lives here, beside the blob, as host-side
//! data.
//!
//! **It decodes the emitted stream rather than recording what the emitter believed.** That costs a
//! second reader of the sequence grammar and buys the only thing worth having: an index built from
//! the packer's own bookkeeping cannot catch a packer that emitted something else. This one can,
//! and it can be held against the engine's own position bytes, so three independent readings of
//! one stream have to agree.
//!
//! Why "the offset of the next event": `v_pattptr` already points past the event just fetched, and
//! it is held across a clip-boundary peek -- the fetch that meets the sequence's `$00` stores 0 and
//! the tick frame resolves the orderlist (`player3.s` `fetch.fin` / `chan_tick.event`). So 0 here
//! means "spent", never "the start of the stream".
//!
//! The decode is byte-directed and takes no axis set. Every prefix has its own value range in the
//! sequence grammar ($bf escape, $c0-$ff command, $a0-$af instrument, $b0-$be the other prefixes,
//! $80-$9f duration, $00-$7f terminator), so a stream decodes the same way whatever code paths the
//! player was built with; what the code paths decide is which constructs the packer can emit, not
//! how a byte reads. What a Note start prefix says is the song's own (`Nst::read`).
use super::nst::{Nst, Op};
use super::Packed;

/// One tick of one sequence, as the host reads the engine back at that tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tick {
    /// `v_pattptr` once the event serving this tick has been fetched: the offset of the next
    /// event, or 0 when the fetch peeked the sequence's `$00`.
    pub next_off: u8,
    /// `v_dur` at this tick. An event of D ticks is `D-1` on its first and 0 on its last; the
    /// tick after that is the next event's (`chan_tick`'s `dec; bmi`).
    pub dur_left: u8,
    /// `v_instr`: the sticky instrument, or `None` where this sequence has not named one yet and
    /// the value is whatever the previous sequence left. A sequence is interned and shared, so it
    /// cannot know its own incoming state -- the orderlist walk resolves the chain, and
    /// `HostIndex::at` returns the resolved value.
    pub instr: Option<u8>,
    /// The sticky duration in force, in ticks (`v_newdur + 1`). Always known: the packer resets
    /// its sticky duration at every clip, so a sequence's first event always names one -- which
    /// is what makes a sequence's tick length intrinsic, and is checked rather than assumed.
    pub dur: u8,
    /// Where the event serving this tick begins -- its first prefix byte.
    pub off: u8,
    /// The event's terminator: a note, `$7e` hold or `$7f` gate-off. Untransposed: the transpose
    /// is the orderlist entry's and is added at the fetch.
    pub term: u8,
    /// The command rows the event carries (1-based, 0 = none), in stream order.
    pub cmd: (u8, u8),
    /// The event carries its own instrument prefix -- a select, which `INS_ROUTE` applies at the
    /// next note init that is not tied (`player3.s` `.note`); `instr` is only the sticky value.
    pub sel: bool,
    /// The event's duration byte is `$9x`, which ties its note (`player3.s`, the fetch's stage 4).
    pub tie: bool,
    /// The event glides into its note (`$b1`, `$b2`, `$b5`, `$b6`), which strikes nothing.
    pub glide: bool,
    /// The frames a late note's `$b7 nn` puts its fetch and its init behind the tick, 0 for none.
    pub late: u8,
    /// What the event's `$b8`-`$be` does to the voice's Note start switches.
    pub nst: Op,
}

/// One orderlist step of one voice: which sequence, at what transpose, over which absolute ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OlStep {
    /// Index into the orderlist's bytes of the sequence reference itself -- the coordinate a host
    /// names a step by.
    pub at: u8,
    /// What `v_olpos` holds while this step plays, which is one past `at`: `seqnext` stores the
    /// cursor after its `iny`, the same "points at the next thing" convention `v_pattptr` uses.
    /// Both are here rather than one plus a remembered +1, because a remembered +1 is exactly the
    /// sort of thing one reader applies and another, a seek, forgets.
    pub next_at: u8,
    pub seq: u8,
    /// The transpose in force (`v_trans`), from the last `$fe nn` pair at or before this step.
    pub transpose: u8,
    /// The first absolute tick this step covers, and how many it covers.
    pub t0: u32,
    pub ticks: u32,
    /// The sticky instrument coming in to this step on the first pass through the orderlist,
    /// resolved along it. A sequence is shared, so the same sequence used twice may enter with
    /// different values.
    pub instr_in: u8,
    /// The same, on every pass after the orderlist has looped: nothing restates the instrument at
    /// the loop target, so a step inside the loop is entered with what the last step left.
    pub instr_in_loop: u8,
    /// What `v_olpos` reads during this step's final event. The engine advances the orderlist at
    /// the tick that event begins, not at the tick the sequence ends: the fetch that decoded it
    /// peeked the `$00` and stored `v_pattptr = 0`, so `chan_tick.event` calls `seqnext` there to
    /// repoint the cursor for the next fetch. So for the whole of a sequence's last event,
    /// `v_olpos` already names the next step -- a real property of the readback, and one a host
    /// inverting `v_olpos` has to know, so it is in the index rather than left to each host.
    pub olpos_tail: u8,
    /// The sequence `v_seqlo`/`v_seqhi` point at during this step's final event -- the next step's,
    /// for the same reason `olpos_tail` is the next step's cursor and by the same instruction:
    /// `seqnext` re-points the pair the moment it runs, which is the tick that final event begins,
    /// and it sets `v_pattptr = 0` at the same time. A host seating a voice mid-final-event has to
    /// write this one rather than the step's own, or the machine plays the right notes until the
    /// clip boundary and then reads the next event out of the wrong stream, with the seat and the
    /// globals both correct. Only a seat needs it.
    pub seq_tail: u8,
    /// What `v_trans` reads during this step's final event, for the same reason and by the same
    /// mechanism: `seqnext` walks the orderlist from `v_olpos` and applies every `$fe nn` pair it
    /// passes on the way to the next sequence byte, so the next step's transpose is already in
    /// force while this step's last event is still sounding.
    pub trans_tail: u8,
}

pub struct HostIndex {
    /// Per sequence, one row per tick of it. Sequences are interned, so two orderlist steps that
    /// name the same sequence share these rows -- which is the whole reason the index is per
    /// sequence and the transpose is not in it.
    pub seq: Vec<Vec<Tick>>,
    pub ol: [Vec<OlStep>; 3],
    /// Per voice: the absolute tick the orderlist's `$ff` loop target lands on.
    pub loop_tick: [u32; 3],
    /// Per voice: how many ticks one pass through the orderlist covers.
    pub ticks: [u32; 3],
}

/// Decode one baked sequence into a row per tick. `held` is `INS_HELD`, which takes bit 7 of an escaped
/// instrument for its own, and `nst` the song's Note start commands.
pub fn index_seq(s: &[u8], held: bool, nst: &Nst) -> Result<Vec<Tick>, String> {
    let mut out: Vec<Tick> = Vec::new();
    let at = |i: usize| -> Result<u8, String> {
        s.get(i).copied().ok_or_else(|| format!("stream ran off its end at {i}"))
    };
    let mut y = 0usize;
    let mut instr: Option<u8> = None;
    let mut dur: Option<u8> = None;
    let mut guard = 0usize;
    loop {
        guard += 1;
        if guard > 256 {
            return Err("stream did not terminate within 256 events".into());
        }
        let off = y as u8;
        if at(y)? == 0 {
            break;              // the `$00` end byte: peeked, never fetched
        }
        let mut cmd = (0u8, 0u8);
        let mut b = at(y)?;
        // ---- the command stage, at most twice (CMD2 chains a second prefix)
        for slot in 0..2 {
            if b == 0xbf {
                y += 1;
                let row = at(y)?;
                if slot == 0 { cmd.0 = row } else { cmd.1 = row }
                y += 1;
                b = at(y)?;
            } else if b >= 0xc0 {
                let row = (b & 0x3f) + 1;
                if slot == 0 { cmd.0 = row } else { cmd.1 = row }
                y += 1;
                b = at(y)?;
            } else {
                break;
            }
        }
        // ---- the instrument, then the $b1-$be prefixes; `$b0 nn` re-enters at `.ins2`, so
        // an instrument escape may itself be followed by a glide or accent prefix.
        let mut seen_instr = false;
        let (mut glide, mut late, mut switches) = (false, 0u8, Op::NONE);
        loop {
            if b == 0xb0 {
                y += 1;
                let nn = at(y)?;
                instr = Some(if held { nn & 0x7f } else { nn });
                y += 1;
                b = at(y)?;
                seen_instr = !held || nn & 0x80 == 0;
                continue;
            }
            if (0xa0..0xb0).contains(&b) {
                instr = Some(b & 0x0f);
                y += 1;
                b = at(y)?;
                seen_instr = true;
                continue;
            }
            // $b1 takes no operand; $b2/$b3/$b5/$b6 and a late note's $b7 take one; $b4 takes none.
            glide |= matches!(b, 0xb1 | 0xb2 | 0xb5 | 0xb6);
            match b {
                0xb1 | 0xb4 => {
                    y += 1;
                    b = at(y)?;
                }
                0xb2 | 0xb3 | 0xb5 | 0xb6 | 0xb7 => {
                    if b == 0xb7 {
                        late = at(y + 1)?;
                    }
                    y += 2;
                    b = at(y)?;
                }
                0xb8..=0xbe => {
                    let (op, n) = nst.read(&s[y..]).ok_or_else(|| format!("the prefix ${b:02x} at {y} names no Note start command of the song's"))?;
                    switches = switches.then(op);
                    y += n;
                    b = at(y)?;
                }
                _ => break,
            }
        }
        // ---- the sticky duration ($8x plain, $9x tie)
        let mut tie = false;
        if (0x80..0xa0).contains(&b) {
            tie = b >= 0x90;
            dur = Some((b & 0x0f) + 1);
            y += 1;
            b = at(y)?;
        }
        let Some(d) = dur else {
            // The packer resets `sticky_dur` at every clip, so this cannot happen -- and if it
            // ever does, a sequence's tick length stops being intrinsic and every index built on
            // it is silently short. Refuse rather than guess a 1.
            return Err(format!("the event at {off} inherits a duration no earlier event set"));
        };
        // ---- the terminator, then the peek that decides `v_pattptr`
        let term = b;
        y += 1;
        let next_off = if at(y)? == 0 { 0 } else { y as u8 };
        for k in 0..d {
            out.push(Tick { next_off, dur_left: d - 1 - k, instr, dur: d, off, term, cmd, sel: seen_instr, tie, glide, late, nst: switches });
        }
        if next_off == 0 {
            break;
        }
    }
    Ok(out)
}

/// Index every sequence of a packed song, and walk each voice's orderlist over it.
pub fn build(p: &Packed) -> Result<HostIndex, String> {
    let mut seq = Vec::with_capacity(p.seqs.len());
    for (i, s) in p.seqs.iter().enumerate() {
        seq.push(index_seq(s, p.axes.ins_held, &p.nst).map_err(|e| format!("sequence {i}: {e}"))?);
    }
    let mut ol: [Vec<OlStep>; 3] = Default::default();
    let mut loop_tick = [0u32; 3];
    let mut ticks = [0u32; 3];
    for v in 0..3 {
        let bytes = &p.ols[v];
        let mut i = 0usize;
        let mut tr = 0u8;
        let mut t = 0u32;
        while i < bytes.len() {
            match bytes[i] {
                0xfe => {
                    // `$fe nn`: the transpose pair. `cmp #$fe / bcc` -- a sequence reference is
                    // 0-253, so the two high bytes are the orderlist's own grammar.
                    tr = *bytes.get(i + 1).ok_or("orderlist ends inside a $fe pair")?;
                    i += 2;
                }
                0xff => break,
                si => {
                    let rows = seq
                        .get(si as usize)
                        .ok_or_else(|| format!("voice {v}: orderlist names sequence {si}, of {}", seq.len()))?;
                    ol[v].push(OlStep {
                        at: i as u8,
                        next_at: (i + 1) as u8,
                        seq: si,
                        transpose: tr,
                        t0: t,
                        ticks: rows.len() as u32,
                        instr_in: 0,      // resolved below, once every step is known
                        instr_in_loop: 0,
                        olpos_tail: 0,
                        trans_tail: 0,
                        seq_tail: 0,
                    });
                    t += rows.len() as u32;
                    i += 1;
                }
            }
        }
        ticks[v] = t;
        // ---- the chains that need every step in hand.
        // The step the orderlist wraps to: the last step's `$ff nn` sends `seqnext`'s cursor
        // there and the walk goes on, so the last step's tail reads the loop target's values.
        let target = bytes
            .iter()
            .rposition(|&b| b == 0xff)
            .and_then(|k| bytes.get(k + 1).copied())
            // The target is a byte index; the step it lands on is the first at or after it, so a
            // target pointing at a `$fe` pair lands on the step that pair introduces.
            .and_then(|t| ol[v].iter().position(|st| st.at >= t))
            .unwrap_or(0);
        loop_tick[v] = ol[v].get(target).map(|st| st.t0).unwrap_or(0);
        for k in 0..ol[v].len() {
            let nx = if k + 1 < ol[v].len() { k + 1 } else { target };
            ol[v][k].olpos_tail = ol[v][nx].next_at;
            ol[v][k].trans_tail = ol[v][nx].transpose;
            ol[v][k].seq_tail = ol[v][nx].seq;
        }
        // The sticky instrument, carried step to step and round the loop: nothing restates it at
        // the loop target, so a step inside the loop is entered with one value on the first pass
        // and another on every pass after it. Both are kept, because one cannot stand for the
        // other and picking the wrong one is a wrong instrument in the overlay, silently.
        let exit: Vec<Option<u8>> = ol[v]
            .iter()
            .map(|st| seq[st.seq as usize].iter().rev().find_map(|r| r.instr))
            .collect();
        let mut carry = 0u8;
        for k in 0..ol[v].len() {
            ol[v][k].instr_in = carry;
            ol[v][k].instr_in_loop = carry;
            if let Some(e) = exit[k] {
                carry = e;
            }
        }
        // `carry` now holds what the last step leaves; that is what the loop target enters with
        // on the second pass. One lap settles it (the carry is a single value), and the second
        // lap checks that rather than assuming it.
        for lap in 0..2 {
            let before: Vec<u8> = ol[v].iter().map(|st| st.instr_in_loop).collect();
            for k in target..ol[v].len() {
                ol[v][k].instr_in_loop = carry;
                if let Some(e) = exit[k] {
                    carry = e;
                }
            }
            let after: Vec<u8> = ol[v].iter().map(|st| st.instr_in_loop).collect();
            if lap > 0 && before == after {
                break;
            }
            if lap == 1 {
                return Err(format!("voice {v}: the sticky instrument does not settle round the loop"));
            }
        }
    }
    Ok(HostIndex { seq, ol, loop_tick, ticks })
}

impl HostIndex {
    /// The `v_olpos` the engine reads at an absolute tick -- `next_at` for most of a step and
    /// `olpos_tail` through its final event (see `OlStep::olpos_tail`).
    pub fn olpos(&self, step: &OlStep, row: &Tick) -> u8 {
        if row.next_off == 0 { step.olpos_tail } else { step.next_at }
    }

    /// The state at an absolute tick of one voice, wrapping through the loop target the way the
    /// engine does. `None` when the voice has no steps at all.
    pub fn at(&self, v: usize, tick: u32) -> Option<(OlStep, Tick)> {
        self.at_pass(v, tick).map(|(s, r, _)| (s, r))
    }

    /// The tick of one pass a free-running host tick falls on: everything before the `$ff` loop
    /// target plays once, everything from it repeats. `None` when the voice has no steps, or when
    /// the target is at the very end and there is nothing to repeat. Pulled out of `at_pass` so
    /// the host has one writer of the wrap to compare its own against: `song::Seats::wrap_tick` is
    /// the model's reading of the same arrangement, and `walk_check` compares them tick by tick.
    pub fn wrap(&self, v: usize, tick: u32) -> Option<u32> {
        let last = self.ol[v].last()?;
        let total = last.t0 + last.ticks;
        if tick < total {
            return Some(tick);
        }
        let lt = self.loop_tick[v];
        if total <= lt {
            return None;
        }
        Some(lt + (tick - lt) % (total - lt))
    }

    /// The same, and whether the tick fell on a pass after the orderlist looped -- which is what
    /// decides between `instr_in` and `instr_in_loop`.
    pub fn at_pass(&self, v: usize, tick: u32) -> Option<(OlStep, Tick, bool)> {
        let steps = &self.ol[v];
        let last = steps.last()?;
        let total = last.t0 + last.ticks;
        let looped = tick >= total;
        let t = self.wrap(v, tick)?;
        let step = *steps.iter().rev().find(|s| s.t0 <= t)?;
        let row = *self.seq[step.seq as usize].get((t - step.t0) as usize)?;
        Some((step, row, looped))
    }

    /// What voice `v`'s Note start switches are set to (`nst`) once every event that begins before `tick`
    /// has been played, from the top.
    pub fn switched(&self, v: usize, tick: u32) -> u8 {
        let over = |from: u32, to: u32, state: u8| {
            let begun = self.ol[v].iter().filter(|s| s.t0 < to && from < s.t0 + s.ticks)
                .flat_map(|s| self.seq[s.seq as usize].iter().zip(s.t0..))
                .filter(|(r, t)| r.nst != Op::NONE && r.dur_left + 1 == r.dur && (from..to).contains(t));
            begun.fold(state, |x, (r, _)| r.nst.on(x))
        };
        let end = self.ol[v].last().map_or(0, |s| s.t0 + s.ticks);
        let state = over(0, tick.min(end), 0);
        // past it round the loop, where one pass leaves what every other does
        match self.wrap(v, tick).filter(|_| tick >= end) {
            Some(t) => over(self.loop_tick[v], t, state),
            None => state,
        }
    }

    /// The sticky instrument the engine shows, resolving the sequence's own value against the
    /// step's incoming carry for the pass this tick is on.
    pub fn instr(&self, step: &OlStep, row: &Tick, looped: bool) -> u8 {
        row.instr
            .unwrap_or(if looped { step.instr_in_loop } else { step.instr_in })
    }
}

