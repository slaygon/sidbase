// The shipped 6502 assembler: `player3.flat.s` (the pre-expanded intermediate
// `tools/preexpand.py` emits) -> .prg + symbol table. It is not a general assembler. Its whole
// job is to emit, byte for byte, what the vendored c2 emits for this player, so every rule here
// is "what c2 does" rather than "what an assembler usually does", and the two that read oddly
// are deliberate:
//
//   * plain absolute and absolute,X always encode absolute, and assert the operand >= $0100.
//     c2 picks zero page whenever the operand value fits in 8 bits (`n.bits()<=8` in
//     c2lib/include/c2/mos/6502.s). The player has no such operand -- every region is >= $0800
//     -- so the two agree on every input that exists; the assert is what makes a future edit
//     that would diverge fail loudly instead of silently emitting a different length.
//   * a branch out of signed-8-bit range is a hard error, never relaxed into a jmp. c2's
//     `c2sr<8>` errors too, and silent relaxation would break byte-parity with c2, the
//     reference that proves this code correct.
//
// Zero page exists, and it is a declared class reached by name, never by value: the caller hands
// `assemble_zp` a set of symbol names, and an operand whose leading identifier is one of them
// encodes zero page -- `lda NAME` is `a5`, `lda (NAME),y` is `b1`. Every other operand stays
// absolute, so a source that declares no such name assembles byte for byte as it would without
// the class. The value is checked at emit time: a declared name that does not land under $0100
// is a hard error, the mirror of the >= $0100 assert above.
//
// The class is caller-supplied rather than a directive in the source because that is what keeps
// an instruction's length independent of everything discovered during assembly. The packer
// assembles the player more than once -- at one layout to learn where its labels fall, then
// bound at the addresses it picks from them (`pack3::image::labels_lenient`) -- and relies on
// every length staying the same between them. A mode chosen from a value would break that the
// moment a bind moved a symbol across $0100; a mode chosen from a directive would break it
// whenever the directive sat after the first use of its own name, because pass 1 would reserve
// three bytes where pass 2 emitted two. Known before pass 1, neither can happen. The player uses
// exactly two such symbols, `$fc/$fd`, as GoatTracker's mt_temp1/2.
//
// Two passes, and exactly two: no encoding depends on a forward reference's value or on anything
// the passes themselves learn, and `.if`/`.org`/`.res` may only read symbols already defined
// where they appear, so the amount of code emitted cannot move between the passes.
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// No operand. `asl` / `lsr` / `ror` bare are the accumulator forms; c2 spells implied and
    /// accumulator with the same bare macro, so they share one mode here.
    Imp,
    Imm,
    Abs,
    AbsX,
    AbsY,
    Rel,
    /// Zero page, reached only through a caller-declared zero-page symbol -- never by an
    /// operand's value fitting in 8 bits, which is how c2 chooses it. See `instruction`.
    Zp,
    /// `(zp),y`, likewise only through a caller-declared zero-page symbol.
    IndY,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Imp => "implied",
            Mode::Imm => "immediate",
            Mode::Abs => "absolute",
            Mode::AbsX => "absolute,x",
            Mode::AbsY => "absolute,y",
            Mode::Rel => "relative",
            Mode::Zp => "zero page",
            Mode::IndY => "(zero page),y",
        }
    }

    fn size(self) -> i64 {
        match self {
            Mode::Imp => 1,
            Mode::Imm | Mode::Rel | Mode::Zp | Mode::IndY => 2,
            Mode::Abs | Mode::AbsX | Mode::AbsY => 3,
        }
    }
}

// The 81 (mnemonic, mode) pairs this assembler takes, and nothing else: an unsupported pair is an
// error rather than a silently-encoded guess. The flag marks the rows whose c2 macro tests
// `n.bits()<=8` -- the mnemonics that have a zero-page counterpart. On an absolute row it is what
// carries the >= $0100 assert; on a `Mode::Zp` row it is the same fact seen from the other side,
// so the flag stays true there and the range check is chosen by mode in `instruction`, not by the
// flag. Every field of every row is checked against c2's own 6502.s.
const TABLE: &[(&str, Mode, u8, bool)] = &[
    ("adc", Mode::Abs, 0x6d, true),
    ("adc", Mode::AbsX, 0x7d, true),
    ("adc", Mode::AbsY, 0x79, false),
    ("adc", Mode::Imm, 0x69, false),
    ("adc", Mode::Zp, 0x65, true),
    ("and", Mode::Abs, 0x2d, true),
    ("and", Mode::AbsX, 0x3d, true),
    ("and", Mode::AbsY, 0x39, false),
    ("and", Mode::Imm, 0x29, false),
    ("asl", Mode::Abs, 0x0e, true),
    ("asl", Mode::Imp, 0x0a, false),
    ("bcc", Mode::Rel, 0x90, false),
    ("bcs", Mode::Rel, 0xb0, false),
    ("beq", Mode::Rel, 0xf0, false),
    ("bmi", Mode::Rel, 0x30, false),
    ("bne", Mode::Rel, 0xd0, false),
    ("bpl", Mode::Rel, 0x10, false),
    ("clc", Mode::Imp, 0x18, false),
    // The table is deliberately "what this player uses", so a new player adds to it -- and each
    // row is what c2 emits for that form.
    ("cmp", Mode::Abs, 0xcd, true),
    ("cmp", Mode::AbsX, 0xdd, true),
    ("cmp", Mode::AbsY, 0xd9, false),
    ("cmp", Mode::Imm, 0xc9, false),
    ("cmp", Mode::IndY, 0xd1, false),
    ("cpx", Mode::Abs, 0xec, true),
    ("cpx", Mode::Imm, 0xe0, false),
    ("cpy", Mode::Imm, 0xc0, false),
    ("dec", Mode::Abs, 0xce, true),
    ("dec", Mode::AbsX, 0xde, true),
    ("dex", Mode::Imp, 0xca, false),
    ("dey", Mode::Imp, 0x88, false),
    ("eor", Mode::AbsX, 0x5d, true),
    ("eor", Mode::Imm, 0x49, false),
    ("inc", Mode::Abs, 0xee, true),
    ("inc", Mode::AbsX, 0xfe, true),
    ("inx", Mode::Imp, 0xe8, false),
    ("iny", Mode::Imp, 0xc8, false),
    ("jmp", Mode::Abs, 0x4c, false),
    ("jsr", Mode::Abs, 0x20, false),
    ("lda", Mode::Abs, 0xad, true),
    ("lda", Mode::AbsX, 0xbd, true),
    ("lda", Mode::AbsY, 0xb9, false),
    ("lda", Mode::Imm, 0xa9, false),
    ("lda", Mode::IndY, 0xb1, false),
    ("lda", Mode::Zp, 0xa5, true),
    ("ldx", Mode::Abs, 0xae, true),
    ("ldx", Mode::AbsY, 0xbe, true),
    ("ldx", Mode::Imm, 0xa2, false),
    ("ldy", Mode::Abs, 0xac, true),
    ("ldy", Mode::AbsX, 0xbc, true),
    ("ldy", Mode::Imm, 0xa0, false),
    ("lsr", Mode::Abs, 0x4e, true),
    ("lsr", Mode::Imp, 0x4a, false),
    ("lsr", Mode::Zp, 0x46, true),
    ("nop", Mode::Imp, 0xea, false),
    ("ora", Mode::Abs, 0x0d, true),
    ("ora", Mode::AbsX, 0x1d, true),
    ("ora", Mode::AbsY, 0x19, false),
    ("ora", Mode::Imm, 0x09, false),
    ("pha", Mode::Imp, 0x48, false),
    ("php", Mode::Imp, 0x08, false),
    ("pla", Mode::Imp, 0x68, false),
    ("plp", Mode::Imp, 0x28, false),
    ("ror", Mode::Abs, 0x6e, true),
    ("ror", Mode::Imp, 0x6a, false),
    ("ror", Mode::Zp, 0x66, true),
    ("rts", Mode::Imp, 0x60, false),
    ("sbc", Mode::AbsX, 0xfd, true),
    ("sbc", Mode::AbsY, 0xf9, false),
    ("sbc", Mode::Imm, 0xe9, false),
    ("sbc", Mode::Zp, 0xe5, true),
    ("sec", Mode::Imp, 0x38, false),
    ("sta", Mode::Abs, 0x8d, true),
    ("sta", Mode::AbsX, 0x9d, true),
    ("sta", Mode::AbsY, 0x99, false),
    ("sta", Mode::Zp, 0x85, true),
    ("stx", Mode::Abs, 0x8e, true),
    ("sty", Mode::Abs, 0x8c, true),
    ("tax", Mode::Imp, 0xaa, false),
    ("tay", Mode::Imp, 0xa8, false),
    ("txa", Mode::Imp, 0x8a, false),
    ("tya", Mode::Imp, 0x98, false),
];

fn lookup(mne: &str, mode: Mode) -> Option<(u8, bool)> {
    TABLE.iter().find(|r| r.0 == mne && r.1 == mode).map(|r| (r.2, r.3))
}

#[derive(Debug)]
pub struct Image {
    /// Lowest address written -- the .prg load address.
    pub load: u16,
    /// 2-byte little-endian load address, then the body. Addresses inside the range that the
    /// source only parked the cursor in read 0, which is what c2 emits (its RAM is zeroed and
    /// `--out-prg - +` writes the whole low..high range).
    pub prg: Vec<u8>,
    /// The zero-page bytes the assembly actually addressed: the min and max operand value of
    /// every instruction that encoded `Mode::Zp` or `Mode::IndY`, or `None` if it addressed
    /// none. Derived, so the export manifest's `zeropage` field reports what the image does
    /// rather than what someone believed it would do.
    pub zp: Option<(u16, u16)>,
    /// Exported labels, name -> address, sorted by address then name. `.equ` constants, caller
    /// bindings and `_`-prefixed internal labels are not exported: c2's .sym holds labels only,
    /// and the pre-expander names the macro-local and anonymous labels c2 never exported with a
    /// leading underscore so the two tables can be compared. A label a binding overrode reports
    /// the effective (caller) address, which is what every reference to it resolved to.
    pub syms: Vec<(String, u16)>,
}

/// Assemble `src`, with `binds` supplying the per-song symbols (PLAYER_ADDR, BLOB_ADDR, the
/// column windows, the section and flat-table addresses, the feature axes). A bound name
/// overrides an `.equ` or a label of the same name rather than colliding with it, which is what
/// makes the flat file's own definitions defaults. Overriding a label the image emitted bytes at
/// is refused -- see `image`.
pub fn assemble(src: &str, binds: &[(String, i64)]) -> Result<Image, String> {
    assemble_zp(src, binds, &[])
}

/// `assemble`, plus the zero-page symbol class: `zp` names the symbols whose operands encode
/// zero page. The set is fixed before pass 1 and never inferred from a value -- see the header.
/// `assemble` is this with an empty class, for a source with no zero-page symbols, which then
/// assembles exactly as it would without the class.
pub fn assemble_zp(src: &str, binds: &[(String, i64)], zp: &[String]) -> Result<Image, String> {
    let mut a = Asm::new(binds)?;
    for name in zp {
        check_name(name).map_err(|e| format!("asm6502: zero-page class: {e}"))?;
        a.zp.insert(name.clone());
    }
    a.pass(src, false)?;
    a.pass(src, true)?;
    a.image()
}

/// `assemble_zp` that does not stop at a false `.assert`: the image where the labels fell, and the
/// messages of the asserts that failed. For a caller that has to reason about a layout the
/// asserts refuse (`pack3::export`'s compact layout finds its pad from these addresses); the
/// bytes of such an image are not to be played.
pub fn assemble_zp_lenient(src: &str, binds: &[(String, i64)], zp: &[String]) -> Result<(Image, Vec<String>), String> {
    let mut a = Asm::new(binds)?;
    a.failed = Some(Vec::new());
    for name in zp {
        check_name(name).map_err(|e| format!("asm6502: zero-page class: {e}"))?;
        a.zp.insert(name.clone());
    }
    a.pass(src, false)?;
    a.pass(src, true)?;
    let failed = a.failed.take().unwrap_or_default();
    Ok((a.image()?, failed))
}

/// The prefix `.assert` failures carry. `choose_base` needs to tell "this candidate address makes
/// a layout assertion false" (skip it) from "the assembler cannot encode this" (a real defect),
/// and the discriminator lives next to the message that produces it so the two cannot drift.
pub const ASSERT_PREFIX: &str = "assertion failed: ";

/// Did `assemble` fail because a `.assert` was false, rather than for any other reason?
/// `contains`, not `starts_with`: `pass` wraps every error with `asm6502 line N: ` and never
/// unwraps it again.
pub fn is_assertion_failure(e: &str) -> bool {
    e.contains(ASSERT_PREFIX)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bound,
    Equ,
    Label,
}

struct Asm {
    syms: HashMap<String, (i64, Kind)>,
    /// The zero-page class: names whose operands encode zero page, supplied by the caller and
    /// complete before pass 1. Deliberately not a variant of `Kind`, which records who defined a
    /// symbol (a zero-page symbol is still bound, `.equ`'d or a label and must keep those
    /// override rules); this is an addressing class, a separate axis.
    zp: HashSet<String>,
    /// min..max of every zero-page operand actually emitted; `None` if none was.
    zp_span: Option<(u16, u16)>,
    labels: Vec<(String, u16)>,
    /// Labels a caller binding overrode, and the address the file defined them at -- which is
    /// what `image` checks against the emitted range.
    overrides: HashMap<String, i64>,
    mem: Vec<u8>,
    used: Vec<bool>,
    pc: i64,
    /// One frame per open `.if`: (this branch emits, `.else` already seen).
    ifs: Vec<(bool, bool)>,
    /// `assemble_zp_lenient`: the messages of the `.assert`s that were false, collected instead
    /// of stopping the assembly. `None` is the strict assembler every other caller gets.
    failed: Option<Vec<String>>,
}

impl Asm {
    fn new(binds: &[(String, i64)]) -> Result<Asm, String> {
        let mut syms = HashMap::new();
        for (k, v) in binds {
            if syms.insert(k.clone(), (*v, Kind::Bound)).is_some() {
                return Err(format!("asm6502: `{k}` bound twice"));
            }
        }
        Ok(Asm {
            syms,
            zp: HashSet::new(),
            zp_span: None,
            labels: Vec::new(),
            overrides: HashMap::new(),
            mem: vec![0u8; 0x10000],
            used: vec![false; 0x10000],
            pc: 0,
            ifs: Vec::new(),
            failed: None,
        })
    }

    fn pass(&mut self, src: &str, emit: bool) -> Result<(), String> {
        self.pc = 0;
        self.ifs.clear();
        for (i, raw) in src.lines().enumerate() {
            let text = strip_comment(raw).trim();
            if text.is_empty() {
                continue;
            }
            self.stmt(text, emit)
                .map_err(|m| format!("asm6502 line {}: {m} -- `{}`", i + 1, raw.trim()))?;
        }
        if !self.ifs.is_empty() {
            return Err(format!("asm6502: {} `.if` without `.endif`", self.ifs.len()));
        }
        Ok(())
    }

    fn active(&self) -> bool {
        self.ifs.iter().all(|f| f.0)
    }

    fn stmt(&mut self, text: &str, emit: bool) -> Result<(), String> {
        let (head, rest) = match text.find(char::is_whitespace) {
            Some(k) => (&text[..k], text[k..].trim()),
            None => (text, ""),
        };
        match head {
            // A nested `.if` under a branch that is not being emitted must not evaluate its
            // condition: its symbols may only exist under the enclosing branch.
            ".if" => {
                let taken = self.active() && self.value(rest)? != 0;
                self.ifs.push((taken, false));
                return Ok(());
            }
            ".else" => {
                let outer = self.ifs[..self.ifs.len().saturating_sub(1)].iter().all(|f| f.0);
                let f = self.ifs.last_mut().ok_or("`.else` without `.if`")?;
                if f.1 {
                    return Err("second `.else` on one `.if`".into());
                }
                f.1 = true;
                f.0 = outer && !f.0;
                return Ok(());
            }
            ".endif" => {
                self.ifs.pop().ok_or("`.endif` without `.if`")?;
                return Ok(());
            }
            _ => {}
        }
        if !self.active() {
            return Ok(());
        }
        match head {
            ".equ" => self.equ(rest, emit),
            ".org" => {
                let v = self.value(rest)?;
                if !(0..=0xffff).contains(&v) {
                    return Err(format!("`.org` to {v:#x}, outside 16-bit memory"));
                }
                self.pc = v;
                Ok(())
            }
            ".res" => {
                let v = self.value(rest)?;
                if v < 0 {
                    return Err(format!("`.res` of {v} bytes"));
                }
                self.pc += v;
                if self.pc > 0x10000 {
                    return Err(format!("`.res` ran the cursor to {:#x}", self.pc));
                }
                Ok(())
            }
            ".byte" => self.bytes(rest, emit),
            ".assert" => self.assert(rest, emit),
            ".if" | ".else" | ".endif" => unreachable!(),
            _ if head.starts_with('.') => Err(format!("unknown directive `{head}`")),
            _ if head.ends_with(':') => {
                if !rest.is_empty() {
                    return Err("one statement per line: nothing may follow a label".into());
                }
                self.label(&head[..head.len() - 1], emit)
            }
            _ => self.instruction(head, rest, emit),
        }
    }

    fn equ(&mut self, rest: &str, emit: bool) -> Result<(), String> {
        let (name, expr) = match rest.find(char::is_whitespace) {
            Some(k) => (&rest[..k], rest[k..].trim()),
            None => return Err("`.equ` wants a name and an expression".into()),
        };
        check_name(name)?;
        if emit {
            return Ok(());
        }
        match self.syms.get(name) {
            // A caller binding wins: the flat file's `.equ` is the default it overrides.
            Some((_, Kind::Bound)) => Ok(()),
            Some(_) => Err(format!("`{name}` is already defined")),
            None => {
                let v = self.value(expr)?;
                self.syms.insert(name.to_string(), (v, Kind::Equ));
                Ok(())
            }
        }
    }

    fn label(&mut self, name: &str, emit: bool) -> Result<(), String> {
        check_name(name)?;
        // A caller binding overrides a label, exactly as it overrides an `.equ`: the bound value
        // is what every reference resolves to and the file's own definition is ignored. That is
        // how the sections the packer places per song are bound (glide_tab, cmd_tab, seq_tab,
        // the seven flat tables, the 26 instrument columns) -- they sit at placeholder addresses
        // in parked regions and land wherever the packer put them, at no fixed stride.
        let bound = matches!(self.syms.get(name), Some((_, Kind::Bound)));
        if emit {
            // The two-pass guarantee, checked rather than assumed. For an overridden label it is
            // the file-defined address that has to be stable; the bound value never moves.
            let at = if bound { self.overrides[name] } else { self.syms[name].0 };
            if at != self.pc {
                return Err(format!("label `{name}` moved {at:#x} -> {:#x} between passes", self.pc));
            }
            return Ok(());
        }
        if self.pc > 0xffff {
            return Err(format!("label `{name}` at {:#x}, outside 16-bit memory", self.pc));
        }
        if bound {
            if self.overrides.insert(name.to_string(), self.pc).is_some() {
                return Err(format!("`{name}` is already defined"));
            }
            let v = self.syms[name].0;
            if !(0..=0xffff).contains(&v) {
                return Err(format!("`{name}` is bound to {v:#x}, outside 16-bit memory"));
            }
            // The table reports the effective address -- what a by-name consumer must poke.
            if !name.starts_with('_') {
                self.labels.push((name.to_string(), v as u16));
            }
            return Ok(());
        }
        if self.syms.contains_key(name) {
            return Err(format!("`{name}` is already defined"));
        }
        self.syms.insert(name.to_string(), (self.pc, Kind::Label));
        if !name.starts_with('_') {
            self.labels.push((name.to_string(), self.pc as u16));
        }
        Ok(())
    }

    fn bytes(&mut self, rest: &str, emit: bool) -> Result<(), String> {
        let items: Vec<&str> = rest.split(',').map(str::trim).collect();
        if items.iter().any(|s| s.is_empty()) {
            return Err("empty `.byte` element".into());
        }
        if !emit {
            self.pc += items.len() as i64;
            return Ok(());
        }
        for it in items {
            let v = self.value(it)?;
            self.put((v & 0xff) as u8)?;
        }
        Ok(())
    }

    /// Is this operand expression a zero-page one? True when its leading identifier is a
    /// declared zero-page name, which covers the two forms the player writes -- `ZP` and `ZP+1`.
    /// Anything else is absolute, so every existing source keeps its existing encoding.
    fn is_zp(&self, expr: &str) -> bool {
        let e = expr.trim_start();
        let head: String = e.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        !head.is_empty() && self.zp.contains(&head)
    }

    fn assert(&mut self, rest: &str, emit: bool) -> Result<(), String> {
        let q = rest.find('"').ok_or("`.assert` wants a quoted message")?;
        let msg = rest[q + 1..].strip_suffix('"').ok_or("unterminated `.assert` message")?;
        if !emit {
            return Ok(());
        }
        if self.value(rest[..q].trim())? == 0 {
            match &mut self.failed {
                Some(f) => f.push(msg.to_string()),
                None => return Err(format!("{ASSERT_PREFIX}{msg}")),
            }
        }
        Ok(())
    }

    fn instruction(&mut self, mne: &str, operand: &str, emit: bool) -> Result<(), String> {
        let (mut mode, expr) = if operand.is_empty() {
            (Mode::Imp, "")
        } else if let Some(e) = operand.strip_prefix('#') {
            (Mode::Imm, e.trim())
        } else {
            // `lda ($12),y` splits exactly like `lda expr,y`, so it is read here explicitly --
            // otherwise it would encode absolute,Y, a different instruction, silently. The only
            // indirect form is `(zp),y` and only on a `.zp`-declared name; `($12),y` on a bare
            // number, and every other indirect shape, is still refused.
            if let Some(inner) = operand.strip_prefix('(') {
                let e = inner
                    .strip_suffix("),y")
                    .or_else(|| inner.strip_suffix("), y"))
                    .ok_or_else(|| format!("indirect addressing is not supported: `{operand}`"))?
                    .trim();
                if !self.is_zp(e) {
                    return Err(format!(
                        "indirect addressing is not supported: `{operand}` -- the only indirect \
                         form is `(zp),y` on a `.zp`-declared name, and `{e}` is not one"
                    ));
                }
                (Mode::IndY, e)
            } else {
                let parts: Vec<&str> = operand.split(',').map(str::trim).collect();
                match parts.as_slice() {
                    [e] if self.is_zp(e) => (Mode::Zp, *e),
                    [e] => (Mode::Abs, *e),
                    [e, "x"] => (Mode::AbsX, *e),
                    [e, "y"] => (Mode::AbsY, *e),
                    _ => return Err(format!("cannot read operand `{operand}`")),
                }
            }
        };
        if mode == Mode::Abs && lookup(mne, Mode::Rel).is_some() {
            mode = Mode::Rel;
        }
        let (op, zp) = lookup(mne, mode)
            .ok_or_else(|| format!("unsupported instruction `{mne}` {}", mode.name()))?;
        if !emit {
            self.pc += mode.size();
            return Ok(());
        }
        if mode == Mode::Imp {
            if !expr.is_empty() {
                return Err(format!("`{mne}` takes no operand"));
            }
            return self.put(op);
        }
        let here = self.pc;
        let v = self.value(expr)?;
        match mode {
            Mode::Imm => {
                self.put(op)?;
                self.put((v & 0xff) as u8)
            }
            Mode::Rel => {
                let off = v - here - 2;
                if !(-128..=127).contains(&off) {
                    return Err(format!(
                        "branch to {v:#06x} from {here:#06x} is {off} bytes, out of signed-8-bit range"
                    ));
                }
                self.put(op)?;
                self.put(off as u8)
            }
            // The mirror of the absolute assert below: a `.zp`-declared name whose value does
            // not fit in a byte would make c2 emit the 3-byte absolute form here, so it is a
            // hard error rather than a truncation. Length is already fixed by pass 1, which is
            // exactly why this has to fail loudly instead of adjusting.
            Mode::Zp | Mode::IndY => {
                if !(0..0x100).contains(&v) {
                    return Err(format!(
                        "`{mne}` {} operand {v:#x} is not in zero page",
                        mode.name()
                    ));
                }
                let b = v as u16;
                self.zp_span = Some(match self.zp_span {
                    Some((lo, hi)) => (lo.min(b), hi.max(b)),
                    None => (b, b),
                });
                self.put(op)?;
                self.put((v & 0xff) as u8)
            }
            _ => {
                // c2 would have picked the zero-page opcode here and emitted one byte fewer.
                if zp && v < 0x100 {
                    return Err(format!(
                        "`{mne}` {} operand {v:#x} is below $0100, where c2 encodes zero page",
                        mode.name()
                    ));
                }
                self.put(op)?;
                self.put((v & 0xff) as u8)?;
                self.put(((v >> 8) & 0xff) as u8)
            }
        }
    }

    fn put(&mut self, b: u8) -> Result<(), String> {
        if !(0..=0xffff).contains(&self.pc) {
            return Err(format!("emitting at {:#x}, outside 16-bit memory", self.pc));
        }
        let a = self.pc as usize;
        if self.used[a] {
            return Err(format!("address ${a:04x} written twice"));
        }
        self.mem[a] = b;
        self.used[a] = true;
        self.pc += 1;
        Ok(())
    }

    fn value(&self, expr: &str) -> Result<i64, String> {
        eval(expr, &self.syms)
    }

    fn image(self) -> Result<Image, String> {
        let load = self.used.iter().position(|&u| u).ok_or("asm6502: nothing was emitted")?;
        let end = self.used.iter().rposition(|&u| u).unwrap() + 1;
        // Overriding a label in a parked region is the point of the override. Overriding one the
        // image actually emitted bytes at would leave that code sitting at its own address while
        // every reference to it pointed somewhere else -- silently, so it is refused here.
        let mut bad: Vec<(&String, &i64)> =
            self.overrides.iter().filter(|(_, at)| (load..end).contains(&(**at as usize))).collect();
        bad.sort();
        if let Some((name, at)) = bad.first() {
            return Err(format!(
                "asm6502: `{name}` is bound by the caller but the file defines it at ${at:04x}, \
                 inside the emitted image ${load:04x}..${:04x}",
                end - 1
            ));
        }
        let mut prg = Vec::with_capacity(2 + end - load);
        prg.extend_from_slice(&(load as u16).to_le_bytes());
        prg.extend_from_slice(&self.mem[load..end]);
        let mut syms = self.labels;
        syms.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        Ok(Image { load: load as u16, prg, zp: self.zp_span, syms })
    }
}

fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

fn name_char(c: char, first: bool) -> bool {
    c.is_ascii_alphabetic() || c == '_' || (!first && (c.is_ascii_digit() || c == '.'))
}

fn check_name(name: &str) -> Result<(), String> {
    let mut cs = name.chars();
    let ok = cs.next().is_some_and(|c| name_char(c, true)) && cs.all(|c| name_char(c, false));
    if ok {
        Ok(())
    } else {
        Err(format!("`{name}` is not a symbol name"))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(i64),
    Sym(String),
    Op(&'static str),
    LPar,
    RPar,
}

// Loosest binding first; C precedence.
const LEVELS: &[&[&str]] = &[
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];
const OPS2: &[&str] = &["<<", ">>", "<=", ">=", "==", "!="];
const OPS1: &[&str] = &["+", "-", "*", "/", "%", "&", "^", "|", "~", "<", ">"];

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let b: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '(' {
            out.push(Tok::LPar);
            i += 1;
        } else if c == ')' {
            out.push(Tok::RPar);
            i += 1;
        } else if c == '$' {
            let start = i + 1;
            let mut j = start;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j == start {
                return Err("`$` with no hex digits".into());
            }
            let t: String = b[start..j].iter().collect();
            out.push(Tok::Num(i64::from_str_radix(&t, 16).map_err(|e| format!("{t}: {e}"))?));
            i = j;
        } else if c.is_ascii_digit() {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let t: String = b[i..j].iter().collect();
            // c2's expressions are C++, where a leading zero means octal. The flat format has
            // decimal only, so refuse the spelling that would mean two things.
            if t.len() > 1 && t.starts_with('0') {
                return Err(format!("`{t}` has a leading zero, which c2 would read as octal"));
            }
            out.push(Tok::Num(t.parse::<i64>().map_err(|e| format!("{t}: {e}"))?));
            i = j;
        } else if name_char(c, true) {
            let mut j = i;
            while j < b.len() && name_char(b[j], false) {
                j += 1;
            }
            out.push(Tok::Sym(b[i..j].iter().collect()));
            i = j;
        } else {
            let two: String = b[i..(i + 2).min(b.len())].iter().collect();
            let one: String = std::iter::once(c).collect();
            if let Some(o) = OPS2.iter().find(|o| **o == two) {
                out.push(Tok::Op(o));
                i += 2;
            } else if let Some(o) = OPS1.iter().find(|o| **o == one) {
                out.push(Tok::Op(o));
                i += 1;
            } else {
                return Err(format!("unexpected `{c}` in expression"));
            }
        }
    }
    Ok(out)
}

struct Parser<'a> {
    t: &'a [Tok],
    i: usize,
    syms: &'a HashMap<String, (i64, Kind)>,
}

impl Parser<'_> {
    fn binary(&mut self, level: usize) -> Result<i64, String> {
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut lhs = self.binary(level + 1)?;
        while let Some(Tok::Op(o)) = self.t.get(self.i) {
            if !LEVELS[level].contains(o) {
                break;
            }
            let o = *o;
            self.i += 1;
            let rhs = self.binary(level + 1)?;
            lhs = match o {
                "|" => lhs | rhs,
                "^" => lhs ^ rhs,
                "&" => lhs & rhs,
                "==" => (lhs == rhs) as i64,
                "!=" => (lhs != rhs) as i64,
                "<=" => (lhs <= rhs) as i64,
                ">=" => (lhs >= rhs) as i64,
                "<" => (lhs < rhs) as i64,
                ">" => (lhs > rhs) as i64,
                "<<" => lhs << rhs,
                ">>" => lhs >> rhs,
                "+" => lhs + rhs,
                "-" => lhs - rhs,
                "*" => lhs * rhs,
                "/" | "%" if rhs == 0 => return Err(format!("division by zero in `{lhs} {o} 0`")),
                "/" => lhs / rhs,
                _ => lhs % rhs,
            };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<i64, String> {
        match self.t.get(self.i) {
            Some(Tok::Op("-")) => {
                self.i += 1;
                Ok(-self.unary()?)
            }
            Some(Tok::Op("~")) => {
                self.i += 1;
                Ok(!self.unary()?)
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<i64, String> {
        match self.t.get(self.i) {
            Some(Tok::Num(n)) => {
                self.i += 1;
                Ok(*n)
            }
            Some(Tok::Sym(s)) => {
                self.i += 1;
                self.syms.get(s).map(|(v, _)| *v).ok_or(format!("undefined symbol `{s}`"))
            }
            Some(Tok::LPar) => {
                self.i += 1;
                let v = self.binary(0)?;
                if self.t.get(self.i) != Some(&Tok::RPar) {
                    return Err("unbalanced `(`".into());
                }
                self.i += 1;
                Ok(v)
            }
            _ => Err("expression ended early".into()),
        }
    }
}

fn eval(expr: &str, syms: &HashMap<String, (i64, Kind)>) -> Result<i64, String> {
    let t = lex(expr)?;
    if t.is_empty() {
        return Err("empty expression".into());
    }
    let mut p = Parser { t: &t, i: 0, syms };
    let v = p.binary(0)?;
    if p.i != t.len() {
        return Err(format!("`{expr}` has {} tokens left over", t.len() - p.i));
    }
    Ok(v)
}

