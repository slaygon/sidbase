#!/usr/bin/env python3
"""Flatten player/c2/player3.s into player/c2/player3.flat.s -- the intermediate the in-process
Rust assembler (sidcore's `asm6502`) reads.

player3.s is not pure asm: c2 #includes it inside its project's c2_pass(), so the C preprocessor
and inline C++ run over it. The shipped assembler must inherit none of that. This tool folds
away everything that is not a feature conditional, a label, an instruction, a byte list or an
org move, and refuses -- loudly -- on any construct it was not built for. That refusal is the
point: a total function over the constructs the player actually uses is checkable, where a
half-implemented c2 is not. (The machinery below also folds c2 macros and manifest bookkeeping,
which player3.s does not use.)

What is folded away:
  * c2 macros, bodies inlined, each expansion given its own local-label scope (which is what c2
    does -- three expansions each branch to their own local label)
  * the inline C++: for-loop unrolls, var/global, c2_info, the fprintf epilogue
  * #include resolution, and the #ifdef branches of the profile's resolved defines (NO_BLOB,
    true: the intermediate is the player body, and the host pokes the blob)
  * local-label scoping and the anonymous `:` / `+` / `-` labels, normalised to flat names

What survives, symbolic:
  * #ifdef/#ifndef/#if on the feature axes (AXES_PLAYER3) -- as `.if` on a 0/1 symbol
  * org and reserve semantics, with the state labels symbolic: the state layout is
    define-dependent, so those addresses resolve at assembly time, not here
  * the per-export parameters (PLAYER_ADDR, BLOB_ADDR, STATE_ADDR, ...) as overridable .equ

A loop whose bound is define-dependent cannot be unrolled here, so each iteration is emitted
as `.if` on the symbolic bound instead -- which is why the flat format's conditionals take an
expression rather than just a define name, and why a condition over several axes needs
nothing new.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)

# ---- profiles -------------------------------------------------------------------------
# A profile is data over one expander: the source, its axes, the defines it resolves and the
# banner. `player3`, the player the editor assembles in process, is the only one.
PROFILES = {}

# player3.s's axes, in the source's own order of declaration (its header comment lists them).
# Seven are derived inside the source from the others (`PFX3`, `BPFX`, `FX_ANY`, `FX_TAILS`, `SWING`
# when a swing-retargeting command implies the table reload, `CMD_FXRESET` when a bend's arrival
# needs its handler, and `NST_PK` where a window that holds the pulse meets a program the notes leave
# running); `RT_SKIP` carries a default of 1. Those keep their derivation -- it is
# emitted as an `.equ` over the other axes, so the rule has one home and a caller that binds the
# derived name overrides it, which is asm6502's own rule for `.equ`. Every other axis defaults to
# 0, so a caller binds only the code paths its song reaches -- exactly what `pack3` writes into
# `song_defs.inc` for c2.
AXES_PLAYER3 = (
    # the walk
    "CMDS", "CMD2", "CMD_ESC", "INSTR_ESC", "TRANSPOSE", "TIE", "TIE_GT", "SWING", "GATE_TICK", "GATE_ON_TICK", "NDL",
    # the Note start command: its form, and the bit each switch sets in the voice's byte (values)
    "NST", "NST_TAB", "NST_LONG", "NST_ON", "NST_P", "NST_C", "NST_H", "NST_R",
    # an export from the loop's start (Last clip wins): init's rows, the swing's step (a value), and how
    # many bytes init puts in of what playing to the start leaves (values)
    "START_ROWS", "START_PHASE", "START_STATE", "START_PLAY", "START_CHIP",
    "START_HELD0", "START_HELD1", "START_HELD2",
    # the hard restart
    "HR", "NOHR", "LEGATO_INS", "LEGATO_STOP", "HR_PARK", "GOFF_LATE", "HR_KEEP_FX", "HR_PULSE_HOLD", "NOHR_PULSE_HOLD", "ARP_WALK", "VIB_SF2", "ADSR_SF2", "GATE_FIRST",
    # notes, glide and the effects
    "ACCENT", "KEYON", "GLIDE", "GLIDE_DEFAULT", "GLIDE_FUSED", "GLIDE_FUSED2",
    "FX_VIB", "FX_CVIB", "FX_PORTA", "CALCSPEED", "VIB_CENTRE", "VIB_OFFSET", "WAVE_ACC", "WAVE_ACC_ROW", "FW_KEEP",
    "ARP_TAB", "ARP_SF2", "ARP_STICKY",
    # the filter
    "FILTER", "FILTER_ANY", "FILT_INT", "FILT_PAGES", "FILT_ROW_ROUTING", "INS_ROUTE", "INS_HELD", "FILT_LO", "FILT_LAST", "CUT_START",
    # the frame order (the origins' rules)
    "RT_SKIP", "VOICES_DOWN", "FX_ON_FETCH", "FX_ON_HOLD", "FX_LATE", "NOTE_LATE", "PULSE_ON_FETCH", "PULSE_SKIP_TICK", "PULSE_SKIP_SEQ", "FETCH_LOADREGS", "FETCH_LADDER", "FETCH_TEST", "FLAG_FOLD", "SEQ_LATE", "CMD_LOW", "PAD_TRIM", "SEQ_SPREAD", "SEQ_SPREAD2", "CMD_PAD", "CMD_VSKIP",
    # the command handlers
    "CMD_ADSR", "CMD_AD", "CMD_SR", "CMD_VIB", "CMD_VOL", "CMD_CUTOFF", "CMD_FILTER",
    "CMD_FROUTE", "CMD_SWING", "CMD_TEMPO", "CMD_MARK", "CMD_FX", "CMD_FXP", "CMD_FXRESET",
    "CMD_RPP", "CMD_RPF", "CMD_VIBSET", "CMD_BEND", "CMD_BENDP", "CMD_BENDL",
    "CMD_ARP", "CMD_ARPM", "CMD_ARPCLR", "CMD_ARPCLRM",
    # the frequency table
    "FREQ_GEN",
    # the register writes
    "BUF_WRITES", "BUF_UP", "BUF_VOICE",
    # multispeed's Instruments mode
    "MULSPEED", "MS_SCHED", "MS_VIB", "MS_FILT", "MS_CLASS", "MS_LANES",
    # derived in the source, kept there
    "PFX3", "BPFX", "FX_ANY", "FX_TAILS", "NST_PK",
)

# The axes bound to a value and not to 1: the bit a Note start switch sets, an export's counts, a pad's bytes.
AXIS_VALUES = ("CMD_PAD", "NST_P", "NST_C", "NST_H", "NST_R", "START_PHASE", "START_STATE", "START_PLAY", "START_CHIP")

PROFILES["player3"] = dict(
    src="player/c2/player3.s", out="player/c2/player3.flat.s",
    axes=AXES_PLAYER3,
    false_defines=(),
    # Resolved true while flattening: `NO_BLOB` guards the blob's `@ = BLOB_ADDR` + include +
    # page check in player3.s. The intermediate is the player body -- the blob is poked at
    # BLOB_ADDR by the host, which is what lets one assembled body serve every edit that moves
    # no section.
    true_defines=("NO_BLOB",),
    bookkeeping=(),
    func_macros={},
    defer_equ=(),
    banner=("; player3.flat.s -- generated by `tools/preexpand.py --profile player3` from",
            ";   player/c2/player3.s. Do not edit it: it must assemble to the same image as c2's",
            ";   own build of player3.s under the same axis set, byte for byte.",
            "; The feature axes and the two addresses (PLAYER_ADDR, BLOB_ADDR) arrive as symbol",
            "; bindings from the caller -- `pack3` computes them, and the editor hands them to",
            "; asm6502 on every edit. So do the song's values the player reads as immediates",
            "; (HR_AD, SONG_VOL, G_V0, ...), which have no default here: `Packed::law_defs`",
            "; binds every one of them for every song.",
            "; The blob is not here: the host pokes it at BLOB_ADDR, which is what lets one",
            "; assembled body serve every edit that does not move a section."),
    # Per-song, both of them, and neither belongs in a song-less intermediate: `song_defs.inc` is
    # the axis binds (which arrive as caller bindings here) and `song_data.inc` is the blob (which
    # the host pokes at BLOB_ADDR). Dropping the blob is what makes one assembled body serve every
    # edit that does not move a section.
    drop_includes=("song_defs.inc", "song_data.inc"),
    axis_defaults=True,
    lead_org=False,
    params=("PLAYER_ADDR", "BLOB_ADDR"),
)

# Set by apply_profile(); the module-level names are what the expander reads.
SRC = OUT = None
AXES = FALSE_DEFINES = BOOKKEEPING = DEFER_EQU = DROP_INCLUDES = PARAMS = ()
TRUE_DEFINES = ()
FUNC_MACROS = {}
AXIS_DEFAULTS = False
PROFILE = "player3"


def apply_profile(name):
    global SRC, OUT, AXES, FALSE_DEFINES, BOOKKEEPING, FUNC_MACROS, DEFER_EQU
    global DROP_INCLUDES, AXIS_DEFAULTS, PARAMS, PROFILE, TRUE_DEFINES
    p = PROFILES[name]
    PROFILE = name
    SRC = os.path.join(ROOT, p["src"])
    OUT = os.path.join(ROOT, p["out"])
    AXES = p["axes"]
    FALSE_DEFINES = p["false_defines"]
    TRUE_DEFINES = p["true_defines"]
    BOOKKEEPING = p["bookkeeping"]
    FUNC_MACROS = p["func_macros"]
    DEFER_EQU = p["defer_equ"]
    DROP_INCLUDES = p["drop_includes"]
    AXIS_DEFAULTS = p["axis_defaults"]
    PARAMS = p["params"]


apply_profile("player3")

BRANCHES = ("bcc", "bcs", "beq", "bmi", "bne", "bpl", "bvc", "bvs")


class Err(Exception):
    pass


def strip_comment(s):
    i = s.find("//")
    return s[:i] if i >= 0 else s


class Line:
    __slots__ = ("text", "src", "n")

    def __init__(self, text, src, n):
        self.text = text
        self.src = src
        self.n = n

    def where(self):
        return f"{self.src}:{self.n}"


def join_continuations(raws):
    """Join backslash continuations (a byte-list #define written over several lines) before
    anything reads them. Returns (first line number, joined text) pairs."""
    out, k = [], 0
    while k < len(raws):
        start, cur = k + 1, raws[k]
        while cur.rstrip().endswith("\\") and k + 1 < len(raws):
            k += 1
            cur = cur.rstrip()[:-1] + " " + raws[k].strip()
        out.append((start, cur))
        k += 1
    return out


def load(path, seen=None):
    """Read a source file into Line records, resolving #include of repo-local files.
    The two c2 library includes are the dialect (opcode macros); the Rust assembler is that
    dialect, so they are dropped rather than read."""
    out = []
    base = os.path.dirname(path)
    name = os.path.relpath(path, ROOT)
    for n, raw in join_continuations(open(path).read().split("\n")):
        m = re.match(r'\s*#\s*include\s+"([^"]+)"', raw)
        if m:
            inc = m.group(1)
            if inc.startswith("c2/") or os.path.basename(inc) in DROP_INCLUDES:
                continue
            out.extend(load(os.path.join(base, inc)))
            continue
        out.append(Line(raw, name, n))
    return out


class Expander:
    def __init__(self, lines):
        self.lines = lines
        self.defines = {}          # name -> body text (object-like only)
        self.define_order = []     # names in definition order, for .equ emission
        self.emitted_equ = set()
        self.macros = {}           # name -> (params, body Lines)
        self.out = []              # flat statements: (kind, payload, where)
        self.scope = None          # current global label, for .local resolution
        self.mac_depth = 0         # >0 while inside a macro expansion
        self.mac_scope = []        # stack of per-expansion scope names
        self.uid = 0
        for n in TRUE_DEFINES:
            self.defines[n] = "1"

    # ---- emission ------------------------------------------------------------------------
    def emit(self, kind, payload, where):
        self.out.append((kind, payload, where))

    def newuid(self, tag):
        self.uid += 1
        return f"_{tag}{self.uid}"

    # ---- expression helpers --------------------------------------------------------------
    def subst(self, text, env):
        """Substitute loop variables and function-like macros. Object-like #defines ride
        through as symbols -- the assembler resolves them from the .equ we emit."""
        # function-like first, innermost-out
        for _ in range(8):
            if not FUNC_MACROS:
                break
            m = re.search(r"\b(%s)\s*\(" % "|".join(FUNC_MACROS), text)
            if not m:
                break
            name = m.group(1)
            i = m.end() - 1
            depth = 0
            for j in range(i, len(text)):
                if text[j] == "(":
                    depth += 1
                elif text[j] == ")":
                    depth -= 1
                    if depth == 0:
                        arg = text[i + 1:j]
                        param, body = FUNC_MACROS[name]
                        rep = re.sub(r"\b%s\b" % param, "(" + arg + ")", body)
                        text = text[:m.start()] + rep + text[j + 1:]
                        break
            else:
                raise Err("unbalanced %s(" % name)
        # loop variables
        if env:
            def rep(m):
                return str(env[m.group(0)]) if m.group(0) in env else m.group(0)
            text = re.sub(r"\b[A-Za-z_]\w*\b", rep, text)
        return text

    def const(self, text, env, where):
        """Evaluate a constant expression. Only used where control flow needs a number:
        loop bounds and the icol[] index. Returns None if it does not resolve."""
        t = self.subst(text, env)
        seen = set()
        for _ in range(16):
            ids = set(re.findall(r"\b[A-Za-z_]\w*\b", t))
            todo = [i for i in ids if i in self.defines and i not in seen]
            if not todo:
                break
            for i in todo:
                seen.add(i)
                t = re.sub(r"\b%s\b" % i, "(" + self.defines[i] + ")", t)
        if re.search(r"\b[A-Za-z_]\w*\b", t):
            return None
        py = re.sub(r"\$([0-9a-fA-F]+)", lambda m: str(int(m.group(1), 16)), t)
        try:
            return int(eval(py, {"__builtins__": {}}, {}))
        except Exception as e:
            raise Err(f"{where}: cannot evaluate {text!r} ({e})")

    def note_used(self, text):
        """Record which #defines an emitted expression names, so only those get an .equ."""
        for i in re.findall(r"\b[A-Za-z_]\w*\b", text):
            if i in self.defines and i not in self.emitted_equ:
                self.emitted_equ.add(i)
                # a define may name others; pull those in too
                self.note_used(self.defines[i])

    # ---- the walk ------------------------------------------------------------------------
    def run(self):
        # A source that never orgs itself starts at PLAYER_ADDR, and the tool supplies that org.
        # player3.s writes `@ = PLAYER_ADDR` where its code starts, after laying out the state at
        # STATE_ADDR, so a leading org here would be a second one immediately overridden.
        if PROFILES[PROFILE].get("lead_org", True):
            self.emit("org", "PLAYER_ADDR", "preexpand")
        self.block(self.lines, 0, len(self.lines), {})
        return self.out

    def block(self, lines, i, end, env):
        while i < end:
            i = self.stmt(lines, i, end, env)

    def stmt(self, lines, i, end, env):
        ln = lines[i]
        raw = ln.text
        t = strip_comment(raw).strip()
        if not t:
            return i + 1

        # ---- preprocessor ----
        m = re.match(r"#\s*(ifdef|ifndef)\s+(\w+)", t)
        if m:
            name = m.group(2)
            cond = name if m.group(1) == "ifdef" else f"{name} == 0"
            return self.conditional(lines, i, end, env, name in AXES, cond, name)
        # `#if <expr>`. The grammar is `defined(X)`, `!`, `&&`, `||`, parens and a bare axis used
        # as a 0/1 value; `flat_cond` translates it into the flat format's own expression language
        # (which has `&`, `|` and `==` but no `&&`, `||` or `!`, and needs none, because every
        # axis is 0 or 1).
        m = re.match(r"#\s*if\s+(.+)$", t)
        if m:
            sym, cond = self.flat_cond(m.group(1), ln.where())
            return self.conditional(lines, i, end, env, sym, cond, None)
        # function-like only when the paren abuts the name -- `#define SEL_GLIDE (X)` is not one
        m = re.match(r"#\s*define\s+(\w+)\(", t)
        if m:
            if m.group(1) not in FUNC_MACROS and m.group(1) not in ("STR", "STR_"):
                raise Err(f"{ln.where()}: unknown function-like #define {m.group(1)}")
            return i + 1
        m = re.match(r"#\s*define\s+(\w+)\s*(.*)$", t)
        if m:
            name, body = m.group(1), m.group(2).strip()
            self.defines[name] = body
            self.define_order.append(name)
            return i + 1
        if re.match(r"#\s*pragma\b", t):
            return i + 1
        m = re.match(r"#\s*error\s+(.*)$", t)
        if m:
            # An `#error` under a symbolic branch is a statement about the axis set, which is
            # exactly what an assembly-time assert is. It survives as one rather than being
            # dropped, so a caller that binds a forbidden pair fails the same way c2 does.
            self.emit("erroronly", m.group(1).strip().replace('"', "'"), ln.where())
            return i + 1
        if re.match(r"#\s*(endif|else|include)", t):
            raise Err(f"{ln.where()}: stray {t.split()[0]}")

        # ---- c2 macro definition ----
        m = re.match(r"macro\s+(\w+)\s*(.*)$", t)
        if m:
            name = m.group(1)
            params = [p.strip().lstrip("@") for p in m.group(2).split(",") if p.strip()]
            body, j = self.grab_braces(lines, i + 1, end)
            self.macros[name] = (params, body)
            return j

        # ---- inline C++ ----
        if re.match(r"for\s*\(", t):
            return self.forloop(lines, i, end, env)
        if re.match(r"if\s*\(", t):
            return self.cppif(lines, i, end, env)
        m = re.match(r"(?:var|global)\s+(\w+)\s*=\s*(.*)$", t)
        if m:
            return self.vardecl(lines, i, m.group(1), m.group(2).strip())
        if re.match(r"(?:cint|unsigned|int)\s+\w+", t):
            raise Err(f"{ln.where()}: C++ local declaration not supported: {t}")
        m = re.match(r"c2_error\s*\(\s*\"([^\"]*)\"", t)
        if m:
            # c2's compile-time abort. The flat format says the same thing with `.assert`, so a
            # check the player states in c2's C++ is a check the shipped assembler makes too --
            # the page-crossing checks and "the player runs into the blob" among them. The printf
            # arguments go: an assert carries a message, not a format.
            self.emit("erroronly", m.group(1).split(":")[0].strip().replace('"', "'"),
                      ln.where())
            return self.skip_stdio(lines, i, end)
        if re.match(r"c2_info\s*\(", t) or re.match(r"(fprintf|FILE|fclose|fopen)\b", t):
            return self.skip_stdio(lines, i, end)
        m = re.match(r"(\w+)\s*(?:\[[^\]]*\])?\s*=\s*(.*)$", t)
        if m and not t.startswith("@"):
            name = m.group(1)
            if name in BOOKKEEPING:
                return i + 1
            if name in ("sf2_on", "sf2_off"):
                # `{ sf2_on = c2_org; }` marks a flush entry -- becomes a plain label
                self.emit("label", name, ln.where())
                return i + 1
            raise Err(f"{ln.where()}: unhandled assignment: {t}")
        # `{ sf2_on = c2_org; }` -- a flush entry captured as an address, because `flush` must
        # stay one label (a second global inside the routine would split it in a per-label cycle
        # profile and end the local-label scope). Here it is simply a label.
        m = re.match(r"^\{\s*(\w+)\s*=\s*c2_org\s*;\s*\}$", t)
        if m:
            self.emit("mark", m.group(1), ln.where())
            return i + 1
        if t == "{":
            # The manifest-authoring epilogue is a bare block. Per-song assembly binds symbols
            # directly, so there is no .patch to author and the whole block goes; any other
            # bare block is a scope the walk simply enters.
            body, j = self.grab_braces(lines, i, end)
            if any("fopen(" in strip_comment(b.text) for b in body):
                return j
            self.block(body, 0, len(body), env)
            return j
        if t == "}":
            return i + 1

        # ---- align ----
        # c2's `align N` moves the cursor up to the next N boundary. The flat format has no such
        # directive, by design: the same thing is said with a label and a `.res` over it, and an
        # `_`-prefixed label is internal by the format's own convention -- asm6502 keeps it out
        # of the exported symbol table -- so the symbol table still matches c2's exactly. Parked
        # bytes read 0 in both.
        m = re.match(r"align\s+(\d+)$", t)
        if m:
            n = int(m.group(1))
            if n & (n - 1):
                raise Err(f"{ln.where()}: align {n} is not a power of two")
            tag = self.newuid("align")
            self.emit("label", tag, ln.where())
            self.emit("res", f"(-{tag}) & {n - 1}", ln.where())
            return i + 1

        # ---- org ----
        m = re.match(r"@\s*=\s*@\s*\+\s*(.*)$", t)
        if m:
            e = self.subst(m.group(1).strip(), env)
            self.note_used(e)
            self.emit("res", e, ln.where())
            return i + 1
        m = re.match(r"@\s*=\s*(.*)$", t)
        if m:
            e = self.subst(m.group(1).strip(), env)
            self.note_used(e)
            self.emit("org", e, ln.where())
            return i + 1

        # ---- labels (may be followed by a statement on the same line) ----
        m = re.match(r"^(\w+)\s*\[([^\]]*)\]\s*:\s*(.*)$", t)
        if m:
            idx = self.const(m.group(2), env, ln.where())
            if idx is None:
                raise Err(f"{ln.where()}: indexed label subscript is not constant")
            base = m.group(1)
            # c2 exports the base name once; the per-window names are internal
            if idx == 0:
                self.emit("label", base, ln.where())
            self.emit("label", f"_{base}_{idx}", ln.where())
            return self.tail(lines, i, m.group(3), env, ln)
        m = re.match(r"^\.(\w+)\s*:\s*(.*)$", t)
        if m:
            self.emit("label", self.local(m.group(1), ln), ln.where())
            return self.tail(lines, i, m.group(2), env, ln)
        m = re.match(r"^(\w+)\s*:\s*(.*)$", t)
        if m:
            name = m.group(1)
            if self.mac_depth == 0:
                self.scope = name
            self.emit("label", name if self.mac_depth == 0 else self.local(name, ln),
                      ln.where())
            return self.tail(lines, i, m.group(2), env, ln)
        m = re.match(r"^:\s*(.*)$", t)
        if m:
            self.emit("anon", None, ln.where())
            return self.tail(lines, i, m.group(1), env, ln)

        return self.tail(lines, i, t, env, ln)

    def local(self, name, ln):
        """A local label's flat name. Inside a macro expansion the scope is the expansion's
        own -- c2 gives each expansion its own -- and those are internal (c2 exports neither
        them nor anonymous labels), hence the leading underscore."""
        if self.mac_depth:
            return f"{self.mac_scope[-1]}.{name}"
        if self.scope is None:
            raise Err(f"{ln.where()}: local label .{name} with no enclosing global label")
        return f"{self.scope}.{name}"

    def tail(self, lines, i, t, env, ln):
        """Whatever followed a label on the same line: an instruction, a byte list, or org."""
        t = t.strip()
        if not t:
            return i + 1
        m = re.match(r"@\s*=\s*@\s*\+\s*(.*)$", t)
        if m:
            e = self.subst(m.group(1).strip(), env)
            self.note_used(e)
            self.emit("res", e, ln.where())
            return i + 1
        m = re.match(r"@\s*=\s*(.*)$", t)
        if m:
            e = self.subst(m.group(1).strip(), env)
            self.note_used(e)
            self.emit("org", e, ln.where())
            return i + 1
        m = re.match(r"^byte\s+(.*)$", t)
        if m:
            parts = []
            for p in self.byte_items(m.group(1)):
                parts.append(self.deref_local(self.subst(p, env), ln))
            for p in parts:
                self.note_used(p)
            self.emit("byte", parts, ln.where())
            return i + 1
        m = re.match(r"^([a-z]{3})\b\s*(.*)$", t)
        if m and (m.group(1) in self.macros or self.is_mnemonic(m.group(1))):
            name, rest = m.group(1), m.group(2).strip()
            if name in self.macros:
                return self.expand(lines, i, name, rest, env, ln)
            self.emit_insn(name, rest, env, ln)
            return i + 1
        m = re.match(r"^(\w+)\s*(.*)$", t)
        if m and m.group(1) in self.macros:
            return self.expand(lines, i, m.group(1), m.group(2).strip(), env, ln)
        raise Err(f"{ln.where()}: unhandled statement: {t}")

    MNEMONICS = set("""adc and asl bcc bcs beq bit bmi bne bpl brk bvc bvs clc cld cli clv
        cmp cpx cpy dec dex dey eor inc inx iny jmp jsr lda ldx ldy lsr nop ora pha php pla
        plp rol ror rti rts sbc sec sed sei sta stx sty tax tay tsx txa txs tya""".split())

    def is_mnemonic(self, s):
        return s in self.MNEMONICS

    def emit_insn(self, mn, operand, env, ln):
        op = self.subst(operand, env).strip()
        # icol[expr] -> the flattened per-window name
        def icol(m):
            idx = self.const(m.group(1), env, ln.where())
            if idx is None:
                raise Err(f"{ln.where()}: icol[] subscript is not constant")
            return f"_icol_{idx}"
        op = re.sub(r"\bicol\s*\[([^\]]*)\]", icol, op)
        op = self.deref_local(op, ln)
        self.note_used(op)
        self.emit("insn", (mn, op), ln.where())

    def deref_local(self, text, ln):
        """A `.name` reference resolves in the same scope its definition would -- the macro
        expansion's own while inside one, otherwise the enclosing global label's.

        A dot that follows a name is not one: `play.fstep` is c2's fully qualified spelling of
        another scope's local, which player3.s writes wherever `init` patches an operand inside
        `play`. Rewriting its tail would give `playinit.fstep`, a symbol nothing defines -- so the
        lookbehind is what separates a qualified reference from a bare local one."""
        return re.sub(r"(?<![A-Za-z_0-9])\.([A-Za-z_]\w*)",
                      lambda m: self.local(m.group(1), ln), text)

    def byte_items(self, s):
        """The elements of a `byte` list, with any list-valued #define spliced in. A body
        holding commas is not a single expression, so it cannot ride through as an .equ the way
        a scalar define does."""
        out = []
        for p in self.split_commas(s):
            p = p.strip()
            if p in self.defines and "," in self.defines[p]:
                out.extend(self.byte_items(self.defines[p]))
            else:
                out.append(p)
        return out

    @staticmethod
    def split_commas(s):
        out, depth, cur = [], 0, ""
        for ch in s:
            if ch == "(":
                depth += 1
            elif ch == ")":
                depth -= 1
            if ch == "," and depth == 0:
                out.append(cur)
                cur = ""
            else:
                cur += ch
        if cur.strip():
            out.append(cur)
        return out

    # ---- conditions ----------------------------------------------------------------------
    def flat_cond(self, expr, where):
        """Translate a cpp `#if` condition into the flat format's expression language.

        Returns (symbolic, text). `symbolic` says whether any axis appears -- if none does, the
        caller resolves the branch here and now, which is what happens to the `#ifndef BLOB_ADDR`
        family. The flat language has `&`, `|`, `==` and parentheses but no `&&`, `||` or `!`;
        it needs none, because every axis is bound to 0 or 1, so `&`/`|` are the logical
        operators and `(X == 0)` is the negation. That equivalence is why this is a translation
        and not an interpretation: refuse anything outside the grammar rather than guess. An axis
        bound to another value (AXIS_VALUES) is asked as `((X == 0) == 0)` beside an `&&`, where
        its bits would be and-ed with the rest's.
        """
        t = strip_comment(expr).strip()
        if "&&" in t:
            t = re.sub(r"(!\s*)?defined\s*\(\s*(%s)\s*\)" % "|".join(AXIS_VALUES),
                       lambda m: f"({m[2]} == 0)" if m[1] else f"(({m[2]} == 0) == 0)", t)
        # defined(X) / !defined(X)
        t = re.sub(r"!\s*defined\s*\(\s*(\w+)\s*\)", r"(\1 == 0)", t)
        t = re.sub(r"defined\s*\(\s*(\w+)\s*\)", r"\1", t)
        # a bare `!X` on an axis used as a value (player3.s writes none today; kept total)
        t = re.sub(r"!\s*([A-Za-z_]\w*)", r"(\1 == 0)", t)
        t = t.replace("&&", "&").replace("||", "|")
        if re.search(r"[!?]|defined", t):
            raise Err(f"{where}: unsupported `#if` condition: {expr.strip()}")
        names = set(re.findall(r"\b[A-Za-z_]\w*\b", t))
        if names & set(AXES):
            unknown = names - set(AXES) - set(self.defines)
            if unknown:
                raise Err(f"{where}: `#if` names {sorted(unknown)}, neither an axis nor a define")
            return True, t
        return False, t

    # ---- structured constructs -----------------------------------------------------------
    def grab_braces(self, lines, i, end):
        """Collect a brace-delimited body starting at or after line i."""
        while i < end and not strip_comment(lines[i].text).strip():
            i += 1
        if i >= end or strip_comment(lines[i].text).strip() != "{":
            raise Err(f"{lines[min(i, end - 1)].where()}: expected '{{'")
        depth, body, j = 0, [], i
        while j < end:
            t = strip_comment(lines[j].text).strip()
            depth += t.count("{") - t.count("}")
            body.append(lines[j])
            j += 1
            if depth == 0:
                break
        if depth:
            raise Err(f"{lines[i].where()}: unterminated block")
        return body[1:-1], j

    def conditional(self, lines, i, end, env, symbolic, cond, name):
        """#ifdef / #ifndef / #if. Concrete for the walk selectors and the per-export defaults,
        symbolic for the feature axes. `cond` is already in the flat format's language."""
        arms, j, depth = [[], []], i + 1, 0
        cur = 0
        while j < end:
            t = strip_comment(lines[j].text).strip()
            if re.match(r"#\s*(ifdef|ifndef|if)\b", t):
                depth += 1
            elif re.match(r"#\s*endif\b", t):
                if depth == 0:
                    j += 1
                    break
                depth -= 1
            elif re.match(r"#\s*elif\b", t) and depth == 0:
                # `#if A / ... / #elif B / ... / #endif` is `#if A / ... / #else / #if B / ...
                # / #endif / #endif`. Rewritten into `arms[1]` as that nesting rather than given a
                # third branch: one shape for the renderer, and `.elif` is not in the flat format.
                cur = 1
                arms[1].append(Line(re.sub(r"#\s*elif\b", "#if", t), lines[j].src, lines[j].n))
                rest = j + 1
                d2 = 0
                while rest < end:
                    t2 = strip_comment(lines[rest].text).strip()
                    if re.match(r"#\s*(ifdef|ifndef|if)\b", t2):
                        d2 += 1
                    elif re.match(r"#\s*endif\b", t2):
                        if d2 == 0:
                            break
                        d2 -= 1
                    arms[1].append(lines[rest])
                    rest += 1
                arms[1].append(Line("#endif", lines[j].src, lines[j].n))
                j = rest + 1
                break
            elif re.match(r"#\s*else\b", t) and depth == 0:
                cur = 1
                j += 1
                continue
            arms[cur].append(lines[j])
            j += 1
        # `#ifndef X / #define X <default> / #endif` where X is an axis is the default idiom, not
        # a derivation: it says "X is 1 unless somebody says otherwise", and the flat format says
        # exactly that with a bare `.equ X 1`, because asm6502 lets a caller binding override an
        # `.equ`. Reading it as a derivation would emit `.equ RT_SKIP (RT_SKIP == 0)`, which is
        # both self-referential and the opposite of what the source means.
        if (name is not None and cond == f"{name} == 0" and not arms[1]
                and self.only_defines(arms[0])
                and self.defined_names(arms[0]) == {name}):
            self.block(arms[0], 0, len(arms[0]), env)
            return j
        if symbolic:
            # A symbolic branch whose whole body is `#define`s is a derived axis, not code: cpp
            # writes "define PFX3 if any prefix axis is on", and the flat form says the same
            # thing as `.equ PFX3 (GLIDE | GLIDE_FUSED | ACCENT | KEYON)`. Emitting it as an
            # `.if` around a `#define` would lose it, because a define made inside one branch is
            # not defined in the other -- and asm6502 lets a caller binding override an `.equ`,
            # so a packer that computes the same code path still wins. Refuse anything but `1`: a
            # guarded value would need a conditional expression the flat language has not got.
            if self.only_defines(arms[0]) and not arms[1]:
                pending = []
                for ln in arms[0]:
                    m = re.match(r"#\s*define\s+(\w+)\s*(.*)$",
                                 strip_comment(ln.text).strip())
                    if not m:
                        continue
                    pending.append((m.group(1), m.group(2).strip(), ln))
                # `#define X 1` under an axis condition is a derived axis: fold the guard into
                # the value and the name is defined either way, which is what every later
                # `#ifdef X` needs.
                if all(b == "1" for _, b, _ in pending):
                    for dn, _b, _ln in pending:
                        # `#if (CMD_SWING || CMD_TEMPO) && !defined(SWING) / #define SWING 1`
                        # carries its own name in the guard for one reason: cpp would warn on a
                        # redefinition. The flat form needs no such clause -- asm6502 lets a
                        # caller binding override an `.equ` -- and keeping it would emit
                        # `.equ SWING ((CMD_SWING | CMD_TEMPO) & (SWING == 0))`, which names a
                        # symbol that does not exist yet. So the self-clause comes out, and the
                        # derivation says what it means: SWING follows from either command.
                        c = re.sub(r"\s*&\s*\(%s == 0\)" % re.escape(dn), "", cond)
                        c = re.sub(r"\(%s == 0\)\s*&\s*" % re.escape(dn), "", c)
                        if re.search(r"\b%s\b" % re.escape(dn), c):
                            raise Err(f"{_ln.where()}: `{dn}`'s own derivation names it in a way "
                                      f"the flat form cannot carry: {cond}")
                        self.defines[dn] = f"({c})"
                        self.note_used(c)
                        self.define_order.append(dn)
                    return j
                # `#define fx_1 fx_none` under `#ifndef FX_VIB` is a label alias: the name is a
                # real label in the other branch, so it must be defined only where the label is
                # absent. That is a guarded `.equ`, which the flat format takes literally --
                # unlike a hoisted one, whose whole point is to be visible in both branches.
                self.note_used(cond)
                self.emit("if", cond, lines[i].where())
                for dn, body, ln in pending:
                    if dn in self.defines:
                        raise Err(f"{ln.where()}: `{dn}` is both a guarded alias and a define")
                    self.emit("equ", (dn, body), ln.where())
                self.emit("endif", None, lines[i].where())
                return j
            # otherwise: both branches survive, guarded
            # The condition may name a define -- `#if RT_SKIP` and the derived axes do. Pull
            # their `.equ`s in, or the assembler meets an undefined symbol in a `.if`.
            self.note_used(cond)
            self.emit("if", cond, lines[i].where())
            self.block(arms[0], 0, len(arms[0]), env)
            if arms[1]:
                self.emit("else", None, lines[i].where())
                self.block(arms[1], 0, len(arms[1]), env)
            self.emit("endif", None, lines[i].where())
            return j
        # Everything else resolves here and now: the walk selectors are deliberately absent
        # (FALSE_DEFINES), and the rest are the `#ifndef BLOB_ADDR` guards around the
        # per-export defaults. Take the branch the define's presence selects.
        if name is None:
            take = arms[0] if self.const(cond, env, lines[i].where()) else arms[1]
        else:
            present = name in self.defines and name not in FALSE_DEFINES
            take = arms[0] if (present == (cond == name)) else arms[1]
        self.block(take, 0, len(take), env)
        return j

    @staticmethod
    def defined_names(arm):
        """The names an all-`#define` branch defines."""
        out = set()
        for ln in arm:
            m = re.match(r"#\s*define\s+(\w+)\s", strip_comment(ln.text).strip())
            if m:
                out.add(m.group(1))
        return out

    @staticmethod
    def only_defines(arm):
        """True when a branch carries nothing but object-like `#define`s (and comments)."""
        seen = False
        for ln in arm:
            t = strip_comment(ln.text).strip()
            if not t:
                continue
            if not re.match(r"#\s*define\s+\w+\s", t):
                return False
            seen = True
        return seen

    def forloop(self, lines, i, end, env):
        t = strip_comment(lines[i].text).strip()
        m = re.match(r"for\s*\(\s*cint\s+(\w+)\s*=\s*([^;]+);\s*([^;]+);\s*\w+\+\+\s*\)", t)
        if not m:
            raise Err(f"{lines[i].where()}: unsupported for-loop header: {t}")
        var, start, cond = m.group(1), m.group(2).strip(), m.group(3).strip()
        # `subst` rewrites every identifier token in an operand, the index-register letter of
        # `lda tab,x` and `lda (ZP),y` included -- a loop variable named x or y turns them into
        # `lda tab,3` and `lda (ZP),0`, silently, and the assembler then reads a mode that was
        # never written. Refused at the bind, where there is one site to guard, rather than at
        # the operand, where a new operand shape would slip past it.
        if var in ("x", "y"):
            raise Err(f"{lines[i].where()}: a for-loop variable may not be named `{var}` -- it "
                      f"would be substituted into the index register of `abs,{var}` and "
                      f"`(zp),y` operands. Rename it (i, n, k).")
        body, j = self.grab_braces(lines, i + 1, end)
        v0 = self.const(start, env, lines[i].where())
        if v0 is None:
            raise Err(f"{lines[i].where()}: for-loop start is not constant")
        # A bound the flattener can evaluate unrolls here. One it cannot -- a size that is
        # define-dependent -- has each iteration emitted under `.if` on the same condition, and
        # the assembler decides how many run.
        probe = self.const(cond, dict(env, **{var: v0}), lines[i].where())
        if probe is None:
            for k in range(self.SYMBOLIC_LOOP_MAX):
                e2 = dict(env, **{var: v0 + k})
                self.emit("if", self.subst(cond, e2), lines[i].where())
                self.block(body, 0, len(body), e2)
                self.emit("endif", None, lines[i].where())
            self.emit("assert", (self.subst(cond, dict(env, **{var: v0 + self.SYMBOLIC_LOOP_MAX})),
                                 f"{lines[i].where()}: symbolic loop exceeded "
                                 f"{self.SYMBOLIC_LOOP_MAX} iterations"), lines[i].where())
            return j
        k = v0
        while True:
            e2 = dict(env, **{var: k})
            if not self.const(cond, e2, lines[i].where()):
                break
            self.block(body, 0, len(body), e2)
            k += 1
            if k - v0 > 4096:
                raise Err(f"{lines[i].where()}: runaway for-loop")
        return j

    SYMBOLIC_LOOP_MAX = 4

    def cppif(self, lines, i, end, env):
        t = strip_comment(lines[i].text).strip()
        m = re.match(r"if\s*\((.*)\)\s*(.*)$", t)
        if not m:
            raise Err(f"{lines[i].where()}: unsupported if: {t}")
        cond, rest = m.group(1).strip(), m.group(2).strip()
        if rest and rest != "{":
            raise Err(f"{lines[i].where()}: single-line if body not supported: {t}")
        if rest == "{":
            body, j = self.grab_braces(lines, i, end)
        else:
            k = i + 1
            while k < end and not strip_comment(lines[k].text).strip():
                k += 1
            if k < end and strip_comment(lines[k].text).strip() == "{":
                body, j = self.grab_braces(lines, k, end)
            else:
                # An unbraced single statement. player3.s writes its compile-time checks that
                # way (`if (code_end > BLOB_ADDR) c2_error(...)`), and refusing the shape would
                # mean editing the player to suit the tool.
                body, j = [lines[k]], k + 1
        els = []
        if j < end and re.match(r"else\b", strip_comment(lines[j].text).strip()):
            els, j = self.grab_braces(lines, j + 1, end)
        val = self.const(cond, env, lines[i].where())
        if val is not None:
            self.block(body if val else els, 0, len(body if val else els), env)
            return j
        self.emit("if", self.subst(cond, env), lines[i].where())
        self.block(body, 0, len(body), env)
        if els:
            self.emit("else", None, lines[i].where())
            self.block(els, 0, len(els), env)
        self.emit("endif", None, lines[i].where())
        return j

    def vardecl(self, lines, i, name, expr):
        """`var x = @` parks the cursor so a region can be described and returned from. The
        flat form is an internal label at that point; `@ = x` becomes `.org` on it."""
        if expr.strip() == "@":
            self.defines[name] = f"_orgsave_{name}"
            self.define_order.append(name)
            self.emit("mark", f"_orgsave_{name}", lines[i].where())
            return i + 1
        if name in BOOKKEEPING or name in ("sf2_on", "sf2_off"):
            return i + 1
        raise Err(f"{lines[i].where()}: unhandled var/global: {name} = {expr}")

    def skip_stdio(self, lines, i, end):
        """The manifest epilogue. Dropped whole -- per-song assembly binds symbols directly,
        so there is no .patch to author."""
        t = strip_comment(lines[i].text).strip()
        depth = t.count("(") - t.count(")")
        j = i + 1
        while depth > 0 and j < end:
            t2 = strip_comment(lines[j].text)
            depth += t2.count("(") - t2.count(")")
            j += 1
        return j

    def expand(self, lines, i, name, argstr, env, ln):
        params, body = self.macros[name]
        # Same hazard as the for-loop variable, at the other site that binds a name into `subst`:
        # a macro parameter named x or y rewrites the index register of every `abs,x` / `(zp),y`
        # operand in the body.
        for p in params:
            if p in ("x", "y"):
                raise Err(f"{ln.where()}: macro {name} has a parameter named `{p}` -- it would "
                          f"be substituted into the index register of `abs,{p}` and `(zp),y` "
                          f"operands. Rename it.")
        args = [a.strip() for a in self.split_commas(argstr)] if argstr else []
        if len(args) != len(params):
            raise Err(f"{ln.where()}: macro {name} takes {len(params)} args, got {len(args)}")
        e2 = dict(env)
        for p, a in zip(params, args):
            e2[p] = self.subst(a, env)
        self.mac_depth += 1
        self.mac_scope.append(self.newuid("m"))
        self.block(body, 0, len(body), e2)
        self.mac_scope.pop()
        self.mac_depth -= 1
        return i + 1


def resolve_anon(stmts):
    """Normalise the anonymous `:` labels and their `+` / `-` references to flat names.

    `+` and `-` resolve to the nearest following / preceding label of any kind, not to the
    nearest anonymous one. That is what c2 does, as its emitted bytes show: a `jmp +` with a
    local `.park` sitting between it and the anonymous `:` assembles to `.park`, not to the `:`.
    Resolving to the anonymous label instead would be a different program -- and a nicer one,
    which is exactly why it has to be the assembler's rule and not ours to improve. It stands
    even when the player holds no such reference, since the flat build must match c2's on any
    source.

    The check that matters: a reference whose nearest label lies on the far side of a surviving
    conditional branch would resolve differently per define set. Nothing here may straddle one,
    and this refuses rather than guesses."""
    out = []
    targets = []          # (index in `out`, name) of every c2-visible label, in order
    nanon = 0
    for kind, payload, where in stmts:
        if kind == "anon":
            nm = f"_a{nanon}"
            nanon += 1
            targets.append((len(out), nm))
            out.append(("label", nm, where))
        elif kind == "label":
            targets.append((len(out), payload))
            out.append((kind, payload, where))
        else:
            # a `mark` is a name c2 holds as a C++ variable rather than a label (the org-save
            # cursors, the two flush entries), so it is not a `+` / `-` target even though it
            # becomes a label here
            out.append(("label" if kind == "mark" else kind, payload, where))

    # The conditional-branch path of every statement: which branch of which conditional block it
    # sits in, outermost first. Depth alone is not enough -- two statements can share a depth and
    # sit in branches that are never both present.
    path_at = []
    stack, nblock = [], 0
    for kind, _, _ in out:
        if kind == "if":
            path_at.append(tuple(map(tuple, stack)))
            stack.append([nblock, 0])
            nblock += 1
        elif kind == "else":
            stack[-1][1] = 1
            path_at.append(tuple(map(tuple, stack[:-1])))
        elif kind == "endif":
            stack.pop()
            path_at.append(tuple(map(tuple, stack)))
        else:
            path_at.append(tuple(map(tuple, stack)))

    def unsafe(target, ref):
        """The resolution is only valid if the target exists whenever the reference does --
        that is, every conditional branch enclosing the target also encloses the reference. A
        target inside a branch the reference sits outside of vanishes for the other define set,
        and a `+` whose nearest following label is inside a branch is the same defect seen from
        the other end."""
        t, r = path_at[target], path_at[ref]
        return t != r[:len(t)]

    for k, (kind, payload, where) in enumerate(out):
        if kind != "insn":
            continue
        mn, op = payload
        if op == "+":
            nxt = [(i, nm) for i, nm in targets if i > k]
            if not nxt:
                raise Err(f"{where}: `+` with no following label")
            i, nm = nxt[0]
            if unsafe(i, k):
                raise Err(f"{where}: `+` resolves to a label inside a conditional arm the "
                          f"reference sits outside of -- normalise by hand")
            out[k] = ("insn", (mn, nm), where)
        elif op == "-":
            prv = [(i, nm) for i, nm in targets if i < k]
            if not prv:
                raise Err(f"{where}: `-` with no preceding label")
            i, nm = prv[-1]
            if unsafe(i, k):
                raise Err(f"{where}: `-` resolves to a label inside a conditional arm the "
                          f"reference sits outside of -- normalise by hand")
            out[k] = ("insn", (mn, nm), where)
    return out


def render(stmts, defines, wanted, define_order):
    lines = list(PROFILES[PROFILE]["banner"]) + [""]
    if AXIS_DEFAULTS:
        # Every axis defaults to 0, so a caller binds only the code paths its song reaches --
        # which is exactly the shape of what `pack3` writes into `song_defs.inc` for c2, and it
        # keeps a bind list naming every axis off every caller. A derived axis gets no default:
        # its `.equ` is its derivation and a second `.equ` of one name is an error in asm6502,
        # by design.
        lines.append("; the axes, defaulted off; a caller binds the ones its song reaches")
        for n in AXES:
            if n not in defines:
                lines.append(f".equ {n} 0")
        lines.append("")
    emitted = set()
    pending = [n for n in define_order if n in wanted]

    def uses(kind, payload):
        if kind == "insn":
            return payload[1]
        if kind == "byte":
            return " ".join(payload)
        if kind in ("org", "res", "if"):
            return payload
        if kind == "assert":
            return payload[0]
        if kind == "equ":
            return payload[1]
        return ""

    # Where each .equ goes. Not simply "before its first use": a define first used inside a
    # conditional branch would be defined only in that branch, so every combination taking the
    # other branch loses it. Hoist to just before the outermost conditional that encloses the
    # use -- still after any label the body names, which is what keeps `sym - sym` bodies
    # resolvable.
    hoist = {}
    depth, block_start = 0, None
    for i, (kind, payload, _) in enumerate(stmts):
        if kind == "if":
            if depth == 0:
                block_start = i
            depth += 1
        at = block_start if depth > 0 else i
        for n in pending:
            if n in DEFER_EQU:
                continue
            if n not in hoist and re.search(r"\b%s\b" % re.escape(n), uses(kind, payload)):
                hoist[n] = at
        if kind == "endif":
            depth -= 1
            if depth == 0:
                block_start = None

    def ensure(n, out):
        """Emit n's .equ, and anything its body names, first -- a define may be written in
        terms of others (STATE_ADDR is written over PLAYER_ADDR) and the assembler resolves
        where it stands."""
        if n in emitted or n not in defines:
            return
        emitted.add(n)
        for dep in re.findall(r"\b[A-Za-z_]\w*\b", defines[n]):
            if dep in defines and dep != n:
                ensure(dep, out)
        out.append(f".equ {n} {defines[n]}")

    for i, (kind, payload, where) in enumerate(stmts):
        for n in pending:
            if hoist.get(n) == i:
                ensure(n, lines)
        if kind == "label":
            lines.append(f"{payload}:")
        elif kind == "org":
            lines.append(f"  .org {payload}")
        elif kind == "res":
            lines.append(f"  .res {payload}")
        elif kind == "byte":
            lines.append("  .byte " + ", ".join(payload))
        elif kind == "insn":
            mn, op = payload
            lines.append(f"  {mn} {op}".rstrip())
        elif kind == "if":
            lines.append(f".if {payload}")
        elif kind == "else":
            lines.append(".else")
        elif kind == "endif":
            lines.append(".endif")
        elif kind == "assert":
            cond, msg = payload
            lines.append(f'.assert ({cond}) == 0 "{msg}"')
        elif kind == "equ":
            lines.append(f"  .equ {payload[0]} {payload[1]}")
        elif kind == "erroronly":
            # A `#error` reached under whatever `.if` encloses it: the branch being taken is the
            # failure, so the assert is unconditionally false where it stands.
            lines.append(f'.assert 0 "{payload}"')
    for n in DEFER_EQU:
        if n in defines and n not in emitted:
            ensure(n, lines)
    return "\n".join(lines) + "\n"


def expand_lines(lines):
    ex = Expander(lines)
    stmts = resolve_anon(ex.run())
    # the per-export parameters are defaults the caller overrides, so they are always emitted
    for n in PARAMS:
        if n in ex.defines:
            ex.emitted_equ.add(n)
    return render(stmts, ex.defines, ex.emitted_equ, ex.define_order), stmts


def expand_text(text, name="<test>"):
    """Expand a source string rather than a file, for checking the expander on hand-written
    cases."""
    return expand_lines([Line(t, name, n) for n, t in join_continuations(text.split("\n"))])[0]


def main():
    a = sys.argv[1:]
    if a and a[0] == "--profile":
        if len(a) < 2 or a[1] not in PROFILES:
            raise Err(f"--profile wants one of {sorted(PROFILES)}")
        apply_profile(a[1])
        a = a[2:]
    src = a[0] if len(a) > 0 else SRC
    out = a[1] if len(a) > 1 else OUT
    text, stmts = expand_lines(load(src))
    open(out, "w").write(text)
    n_insn = sum(1 for k, _, _ in stmts if k == "insn")
    n_lab = sum(1 for k, _, _ in stmts if k == "label")
    n_if = sum(1 for k, _, _ in stmts if k == "if")
    print(f"preexpand[{PROFILE}]: {out}")
    print(f"  {len(text.splitlines())} lines, {n_insn} instructions, {n_lab} labels, "
          f"{n_if} conditionals")


if __name__ == "__main__":
    try:
        main()
    except Err as e:
        sys.exit(f"preexpand: {e}")
