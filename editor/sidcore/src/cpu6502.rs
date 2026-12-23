// A cycle-exact NMOS 6502, so the editor can preview the shipping player image itself
// instead of a re-implementation of it. Two properties are load-bearing and neither is
// negotiable:
//
//   - Cycle accounting matches py65's mpu6502 exactly (page-cross penalties on the
//     read-indexed modes only, +1/+2 on taken branches). A trace from this core is
//     byte-identical to a py65 trace of the same .sid, so any deviation from py65 is a
//     bug here by definition, including the places py65 is itself a simplification of
//     NMOS (a RMW logs one write, not the dummy write then the real one -- the player
//     never RMWs a SID register).
//   - A SID write is stamped with the cycle count as of the start of the instruction
//     issuing it. py65 adds an instruction's cycles after executing it, so its
//     observer sees the pre-instruction total; the whole point of this core is write
//     timing, so it reproduces that convention rather than a more defensible one.
//
// Documented opcodes only: an unknown opcode panics rather than degrading to NOP. The
// player uses none, but a future one may want them -- a loud failure is what makes that
// a decision instead of a silent drift.

pub const SID_LO: u16 = 0xd400;
pub const SID_HI: u16 = 0xd418;

// $01ff/$01fe hold a return address of $fffe, so the RTS closing a play() call lands on
// $ffff and the driver loop stops.
const RET_SENTINEL: u16 = 0xffff;

pub struct Bus {
    pub ram: Box<[u8; 0x10000]>,
    /// (absolute cpu cycle, register 0..=0x18, value). The caller subtracts its own
    /// frame base and clears between frames.
    pub writes: Vec<(u64, u8, u8)>,
}

impl Bus {
    pub fn new() -> Self {
        Bus { ram: vec![0u8; 0x10000].into_boxed_slice().try_into().unwrap(), writes: Vec::new() }
    }

    pub fn load(&mut self, addr: u16, bytes: &[u8]) {
        for (i, b) in bytes.iter().enumerate() {
            self.ram[(addr as usize + i) & 0xffff] = *b;
        }
    }

    #[inline]
    fn read(&self, a: u16) -> u8 {
        self.ram[a as usize]
    }

    #[inline]
    fn write(&mut self, a: u16, v: u8, cyc: u64) {
        if (SID_LO..=SID_HI).contains(&a) {
            self.writes.push((cyc, (a - SID_LO) as u8, v));
        }
        self.ram[a as usize] = v;
    }
}

/// The address the instruction `op arg` reaches when it takes one whole, plain or indexed, and whether it
/// reads what is there before it writes it.
pub fn reaches(op: u8, arg: u16, x: u8, y: u8) -> Option<(u16, bool)> {
    let at = match op & 0x1f {
        _ if matches!(op, 0x20 | 0x4c | 0x6c) => return None, // jsr, jmp: an address to go to
        0x0c..=0x0e => arg,
        0x19 => arg.wrapping_add(y as u16),
        0x1e if op == 0xbe => arg.wrapping_add(y as u16),
        0x1c..=0x1e => arg.wrapping_add(x as u16),
        _ => return None,
    };
    Some((at, op & 0xe0 != 0x80)) // the stores
}

/// Split a PSID/RSID file into (load address, body, init, play).
pub fn load_psid(d: &[u8]) -> (u16, Vec<u8>, u16, u16) {
    assert!(&d[0..4] == b"PSID" || &d[0..4] == b"RSID", "not a PSID file");
    let off = u16::from_be_bytes([d[6], d[7]]) as usize;
    let load = u16::from_be_bytes([d[8], d[9]]);
    let init = u16::from_be_bytes([d[10], d[11]]);
    let play = u16::from_be_bytes([d[12], d[13]]);
    let body = &d[off..];
    if load == 0 {
        // load address 0 in the header means "the first two body bytes carry it"
        (u16::from_le_bytes([body[0], body[1]]), body[2..].to_vec(), init, play)
    } else {
        (load, body.to_vec(), init, play)
    }
}

const C: u8 = 0x01;
const Z: u8 = 0x02;
const I: u8 = 0x04;
const DEC: u8 = 0x08;
const BRK: u8 = 0x10;
const UNU: u8 = 0x20;
const V: u8 = 0x40;
const N: u8 = 0x80;

pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub pc: u16,
    pub p: u8,
    pub cycles: u64,
    exc: u32, // page-cross / branch penalties for the instruction in flight
}

impl Default for Cpu {
    fn default() -> Self {
        Cpu { a: 0, x: 0, y: 0, sp: 0xfd, pc: 0, p: BRK | UNU, cycles: 0, exc: 0 }
    }
}

impl Cpu {
    /// Call `addr` as a subroutine and run until its RTS. Panics rather than spinning
    /// forever: a player that does not return is a bug worth stopping on.
    pub fn run_call(&mut self, bus: &mut Bus, addr: u16) {
        self.run_call_seen(bus, addr, |_, _| {});
    }

    /// `run_call`, with `see` shown the machine before each instruction.
    pub fn run_call_seen(&mut self, bus: &mut Bus, addr: u16, mut see: impl FnMut(&Cpu, &Bus)) {
        bus.ram[0x01ff] = 0xff;
        bus.ram[0x01fe] = 0xfe;
        self.sp = 0xfd;
        self.pc = addr;
        for _ in 0..5_000_000u32 {
            if self.pc == RET_SENTINEL {
                return;
            }
            see(self, bus);
            self.step(bus);
        }
        panic!("run_call({addr:#06x}) did not return");
    }

    /// `run_call`, stopping as well when the PC reaches any of `stops` -- a routine's tail jumps,
    /// for a host that wants what the routine decides without the work it hands on to.
    pub fn run_until(&mut self, bus: &mut Bus, addr: u16, stops: &[u16]) {
        bus.ram[0x01ff] = 0xff;
        bus.ram[0x01fe] = 0xfe;
        self.sp = 0xfd;
        self.pc = addr;
        for _ in 0..5_000_000u32 {
            if self.pc == RET_SENTINEL || stops.contains(&self.pc) {
                return;
            }
            self.step(bus);
        }
        panic!("run_until({addr:#06x}) did not return");
    }

    pub fn step(&mut self, bus: &mut Bus) {
        let op = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        self.exc = 0;
        let base = self.exec(bus, op);
        self.cycles += base as u64 + self.exc as u64;
    }

    // ---- operand fetch / addressing -------------------------------------------------

    #[inline]
    fn imm(&mut self, bus: &Bus) -> u8 {
        let v = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    #[inline]
    fn abs(&mut self, bus: &Bus) -> u16 {
        let lo = self.imm(bus) as u16;
        let hi = self.imm(bus) as u16;
        lo | (hi << 8)
    }

    // Zero-page indirect fetch with the NMOS wrap ($ff reads its high byte from $00).
    #[inline]
    fn ind_zp(&self, bus: &Bus, z: u8) -> u16 {
        bus.read(z as u16) as u16 | (bus.read(z.wrapping_add(1) as u16) as u16) << 8
    }

    #[inline]
    fn indexed(&mut self, base: u16, idx: u8, penalty: bool) -> u16 {
        let a = base.wrapping_add(idx as u16);
        if penalty && (a & 0xff00) != (base & 0xff00) {
            self.exc += 1;
        }
        a
    }

    fn zp(&mut self, bus: &Bus) -> u16 {
        self.imm(bus) as u16
    }
    fn zpx(&mut self, bus: &Bus) -> u16 {
        self.imm(bus).wrapping_add(self.x) as u16
    }
    fn zpy(&mut self, bus: &Bus) -> u16 {
        self.imm(bus).wrapping_add(self.y) as u16
    }
    fn abx(&mut self, bus: &Bus, penalty: bool) -> u16 {
        let b = self.abs(bus);
        self.indexed(b, self.x, penalty)
    }
    fn aby(&mut self, bus: &Bus, penalty: bool) -> u16 {
        let b = self.abs(bus);
        self.indexed(b, self.y, penalty)
    }
    fn inx(&mut self, bus: &Bus) -> u16 {
        let z = self.imm(bus).wrapping_add(self.x);
        self.ind_zp(bus, z)
    }
    fn iny(&mut self, bus: &Bus, penalty: bool) -> u16 {
        let z = self.imm(bus);
        let b = self.ind_zp(bus, z);
        self.indexed(b, self.y, penalty)
    }

    // ---- stack ----------------------------------------------------------------------

    #[inline]
    fn push(&mut self, bus: &mut Bus, v: u8) {
        bus.ram[0x0100 + self.sp as usize] = v;
        self.sp = self.sp.wrapping_sub(1);
    }
    #[inline]
    fn pop(&mut self, bus: &Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.ram[0x0100 + self.sp as usize]
    }
    fn push16(&mut self, bus: &mut Bus, v: u16) {
        self.push(bus, (v >> 8) as u8);
        self.push(bus, v as u8);
    }
    fn pop16(&mut self, bus: &Bus) -> u16 {
        let lo = self.pop(bus) as u16;
        let hi = self.pop(bus) as u16;
        lo | (hi << 8)
    }

    // ---- flags / alu ----------------------------------------------------------------

    #[inline]
    fn set_zn(&mut self, v: u8) {
        self.p = (self.p & !(Z | N)) | if v == 0 { Z } else { 0 } | (v & N);
    }

    fn adc(&mut self, v: u8) {
        // The player never sets D; binary-only keeps this honest rather than shipping an
        // untested BCD path that nothing would ever exercise.
        debug_assert!(self.p & DEC == 0, "decimal mode ADC/SBC is not modelled");
        let s = self.a as u16 + v as u16 + (self.p & C) as u16;
        let r = s as u8;
        self.p &= !(C | V);
        if s > 0xff {
            self.p |= C;
        }
        if ((self.a ^ r) & (v ^ r) & 0x80) != 0 {
            self.p |= V;
        }
        self.a = r;
        self.set_zn(r);
    }

    fn compare(&mut self, reg: u8, v: u8) {
        let t = reg.wrapping_sub(v);
        self.p = (self.p & !C) | if reg >= v { C } else { 0 };
        self.set_zn(t);
    }

    fn bit(&mut self, v: u8) {
        self.p &= !(Z | N | V);
        if self.a & v == 0 {
            self.p |= Z;
        }
        self.p |= v & (N | V);
    }

    fn asl(&mut self, v: u8) -> u8 {
        self.p = (self.p & !C) | (v >> 7);
        let r = v << 1;
        self.set_zn(r);
        r
    }
    fn lsr(&mut self, v: u8) -> u8 {
        self.p = (self.p & !C) | (v & 1);
        let r = v >> 1;
        self.set_zn(r);
        r
    }
    fn rol(&mut self, v: u8) -> u8 {
        let c = self.p & C;
        self.p = (self.p & !C) | (v >> 7);
        let r = (v << 1) | c;
        self.set_zn(r);
        r
    }
    fn ror(&mut self, v: u8) -> u8 {
        let c = self.p & C;
        self.p = (self.p & !C) | (v & 1);
        let r = (v >> 1) | (c << 7);
        self.set_zn(r);
        r
    }

    // Read-modify-write helper: py65 logs a single write, so this does too.
    fn rmw(&mut self, bus: &mut Bus, a: u16, f: impl Fn(&mut Self, u8) -> u8) {
        let v = bus.read(a);
        let r = f(self, v);
        let cyc = self.cycles;
        bus.write(a, r, cyc);
    }

    fn store(&mut self, bus: &mut Bus, a: u16, v: u8) {
        let cyc = self.cycles;
        bus.write(a, v, cyc);
    }

    fn branch(&mut self, bus: &Bus, take: bool) {
        let off = self.imm(bus) as i8;
        if take {
            self.exc += 1;
            let t = self.pc.wrapping_add(off as u16);
            if (t & 0xff00) != (self.pc & 0xff00) {
                self.exc += 1;
            }
            self.pc = t;
        }
    }

    // ---- the instruction set --------------------------------------------------------

    fn exec(&mut self, bus: &mut Bus, op: u8) -> u32 {
        match op {
            // LDA
            0xa9 => { let v = self.imm(bus); self.a = v; self.set_zn(v); 2 }
            0xa5 => { let a = self.zp(bus); let v = bus.read(a); self.a = v; self.set_zn(v); 3 }
            0xb5 => { let a = self.zpx(bus); let v = bus.read(a); self.a = v; self.set_zn(v); 4 }
            0xad => { let a = self.abs(bus); let v = bus.read(a); self.a = v; self.set_zn(v); 4 }
            0xbd => { let a = self.abx(bus, true); let v = bus.read(a); self.a = v; self.set_zn(v); 4 }
            0xb9 => { let a = self.aby(bus, true); let v = bus.read(a); self.a = v; self.set_zn(v); 4 }
            0xa1 => { let a = self.inx(bus); let v = bus.read(a); self.a = v; self.set_zn(v); 6 }
            0xb1 => { let a = self.iny(bus, true); let v = bus.read(a); self.a = v; self.set_zn(v); 5 }
            // LDX
            0xa2 => { let v = self.imm(bus); self.x = v; self.set_zn(v); 2 }
            0xa6 => { let a = self.zp(bus); let v = bus.read(a); self.x = v; self.set_zn(v); 3 }
            0xb6 => { let a = self.zpy(bus); let v = bus.read(a); self.x = v; self.set_zn(v); 4 }
            0xae => { let a = self.abs(bus); let v = bus.read(a); self.x = v; self.set_zn(v); 4 }
            0xbe => { let a = self.aby(bus, true); let v = bus.read(a); self.x = v; self.set_zn(v); 4 }
            // LDY
            0xa0 => { let v = self.imm(bus); self.y = v; self.set_zn(v); 2 }
            0xa4 => { let a = self.zp(bus); let v = bus.read(a); self.y = v; self.set_zn(v); 3 }
            0xb4 => { let a = self.zpx(bus); let v = bus.read(a); self.y = v; self.set_zn(v); 4 }
            0xac => { let a = self.abs(bus); let v = bus.read(a); self.y = v; self.set_zn(v); 4 }
            0xbc => { let a = self.abx(bus, true); let v = bus.read(a); self.y = v; self.set_zn(v); 4 }
            // STA
            0x85 => { let a = self.zp(bus); self.store(bus, a, self.a); 3 }
            0x95 => { let a = self.zpx(bus); self.store(bus, a, self.a); 4 }
            0x8d => { let a = self.abs(bus); self.store(bus, a, self.a); 4 }
            0x9d => { let a = self.abx(bus, false); self.store(bus, a, self.a); 5 }
            0x99 => { let a = self.aby(bus, false); self.store(bus, a, self.a); 5 }
            0x81 => { let a = self.inx(bus); self.store(bus, a, self.a); 6 }
            0x91 => { let a = self.iny(bus, false); self.store(bus, a, self.a); 6 }
            // STX / STY
            0x86 => { let a = self.zp(bus); self.store(bus, a, self.x); 3 }
            0x96 => { let a = self.zpy(bus); self.store(bus, a, self.x); 4 }
            0x8e => { let a = self.abs(bus); self.store(bus, a, self.x); 4 }
            0x84 => { let a = self.zp(bus); self.store(bus, a, self.y); 3 }
            0x94 => { let a = self.zpx(bus); self.store(bus, a, self.y); 4 }
            0x8c => { let a = self.abs(bus); self.store(bus, a, self.y); 4 }
            // ORA
            0x09 => { let v = self.imm(bus); self.a |= v; self.set_zn(self.a); 2 }
            0x05 => { let a = self.zp(bus); self.a |= bus.read(a); self.set_zn(self.a); 3 }
            0x15 => { let a = self.zpx(bus); self.a |= bus.read(a); self.set_zn(self.a); 4 }
            0x0d => { let a = self.abs(bus); self.a |= bus.read(a); self.set_zn(self.a); 4 }
            0x1d => { let a = self.abx(bus, true); self.a |= bus.read(a); self.set_zn(self.a); 4 }
            0x19 => { let a = self.aby(bus, true); self.a |= bus.read(a); self.set_zn(self.a); 4 }
            0x01 => { let a = self.inx(bus); self.a |= bus.read(a); self.set_zn(self.a); 6 }
            0x11 => { let a = self.iny(bus, true); self.a |= bus.read(a); self.set_zn(self.a); 5 }
            // AND
            0x29 => { let v = self.imm(bus); self.a &= v; self.set_zn(self.a); 2 }
            0x25 => { let a = self.zp(bus); self.a &= bus.read(a); self.set_zn(self.a); 3 }
            0x35 => { let a = self.zpx(bus); self.a &= bus.read(a); self.set_zn(self.a); 4 }
            0x2d => { let a = self.abs(bus); self.a &= bus.read(a); self.set_zn(self.a); 4 }
            0x3d => { let a = self.abx(bus, true); self.a &= bus.read(a); self.set_zn(self.a); 4 }
            0x39 => { let a = self.aby(bus, true); self.a &= bus.read(a); self.set_zn(self.a); 4 }
            0x21 => { let a = self.inx(bus); self.a &= bus.read(a); self.set_zn(self.a); 6 }
            0x31 => { let a = self.iny(bus, true); self.a &= bus.read(a); self.set_zn(self.a); 5 }
            // EOR
            0x49 => { let v = self.imm(bus); self.a ^= v; self.set_zn(self.a); 2 }
            0x45 => { let a = self.zp(bus); self.a ^= bus.read(a); self.set_zn(self.a); 3 }
            0x55 => { let a = self.zpx(bus); self.a ^= bus.read(a); self.set_zn(self.a); 4 }
            0x4d => { let a = self.abs(bus); self.a ^= bus.read(a); self.set_zn(self.a); 4 }
            0x5d => { let a = self.abx(bus, true); self.a ^= bus.read(a); self.set_zn(self.a); 4 }
            0x59 => { let a = self.aby(bus, true); self.a ^= bus.read(a); self.set_zn(self.a); 4 }
            0x41 => { let a = self.inx(bus); self.a ^= bus.read(a); self.set_zn(self.a); 6 }
            0x51 => { let a = self.iny(bus, true); self.a ^= bus.read(a); self.set_zn(self.a); 5 }
            // ADC
            0x69 => { let v = self.imm(bus); self.adc(v); 2 }
            0x65 => { let a = self.zp(bus); let v = bus.read(a); self.adc(v); 3 }
            0x75 => { let a = self.zpx(bus); let v = bus.read(a); self.adc(v); 4 }
            0x6d => { let a = self.abs(bus); let v = bus.read(a); self.adc(v); 4 }
            0x7d => { let a = self.abx(bus, true); let v = bus.read(a); self.adc(v); 4 }
            0x79 => { let a = self.aby(bus, true); let v = bus.read(a); self.adc(v); 4 }
            0x61 => { let a = self.inx(bus); let v = bus.read(a); self.adc(v); 6 }
            0x71 => { let a = self.iny(bus, true); let v = bus.read(a); self.adc(v); 5 }
            // SBC
            0xe9 => { let v = self.imm(bus); self.adc(!v); 2 }
            0xe5 => { let a = self.zp(bus); let v = bus.read(a); self.adc(!v); 3 }
            0xf5 => { let a = self.zpx(bus); let v = bus.read(a); self.adc(!v); 4 }
            0xed => { let a = self.abs(bus); let v = bus.read(a); self.adc(!v); 4 }
            0xfd => { let a = self.abx(bus, true); let v = bus.read(a); self.adc(!v); 4 }
            0xf9 => { let a = self.aby(bus, true); let v = bus.read(a); self.adc(!v); 4 }
            0xe1 => { let a = self.inx(bus); let v = bus.read(a); self.adc(!v); 6 }
            0xf1 => { let a = self.iny(bus, true); let v = bus.read(a); self.adc(!v); 5 }
            // CMP
            0xc9 => { let v = self.imm(bus); self.compare(self.a, v); 2 }
            0xc5 => { let a = self.zp(bus); let v = bus.read(a); self.compare(self.a, v); 3 }
            0xd5 => { let a = self.zpx(bus); let v = bus.read(a); self.compare(self.a, v); 4 }
            0xcd => { let a = self.abs(bus); let v = bus.read(a); self.compare(self.a, v); 4 }
            0xdd => { let a = self.abx(bus, true); let v = bus.read(a); self.compare(self.a, v); 4 }
            0xd9 => { let a = self.aby(bus, true); let v = bus.read(a); self.compare(self.a, v); 4 }
            0xc1 => { let a = self.inx(bus); let v = bus.read(a); self.compare(self.a, v); 6 }
            0xd1 => { let a = self.iny(bus, true); let v = bus.read(a); self.compare(self.a, v); 5 }
            // CPX / CPY
            0xe0 => { let v = self.imm(bus); self.compare(self.x, v); 2 }
            0xe4 => { let a = self.zp(bus); let v = bus.read(a); self.compare(self.x, v); 3 }
            0xec => { let a = self.abs(bus); let v = bus.read(a); self.compare(self.x, v); 4 }
            0xc0 => { let v = self.imm(bus); self.compare(self.y, v); 2 }
            0xc4 => { let a = self.zp(bus); let v = bus.read(a); self.compare(self.y, v); 3 }
            0xcc => { let a = self.abs(bus); let v = bus.read(a); self.compare(self.y, v); 4 }
            // BIT
            0x24 => { let a = self.zp(bus); let v = bus.read(a); self.bit(v); 3 }
            0x2c => { let a = self.abs(bus); let v = bus.read(a); self.bit(v); 4 }
            // shifts / rotates
            0x0a => { self.a = self.asl(self.a); 2 }
            0x06 => { let a = self.zp(bus); self.rmw(bus, a, Self::asl); 5 }
            0x16 => { let a = self.zpx(bus); self.rmw(bus, a, Self::asl); 6 }
            0x0e => { let a = self.abs(bus); self.rmw(bus, a, Self::asl); 6 }
            0x1e => { let a = self.abx(bus, false); self.rmw(bus, a, Self::asl); 7 }
            0x4a => { self.a = self.lsr(self.a); 2 }
            0x46 => { let a = self.zp(bus); self.rmw(bus, a, Self::lsr); 5 }
            0x56 => { let a = self.zpx(bus); self.rmw(bus, a, Self::lsr); 6 }
            0x4e => { let a = self.abs(bus); self.rmw(bus, a, Self::lsr); 6 }
            0x5e => { let a = self.abx(bus, false); self.rmw(bus, a, Self::lsr); 7 }
            0x2a => { self.a = self.rol(self.a); 2 }
            0x26 => { let a = self.zp(bus); self.rmw(bus, a, Self::rol); 5 }
            0x36 => { let a = self.zpx(bus); self.rmw(bus, a, Self::rol); 6 }
            0x2e => { let a = self.abs(bus); self.rmw(bus, a, Self::rol); 6 }
            0x3e => { let a = self.abx(bus, false); self.rmw(bus, a, Self::rol); 7 }
            0x6a => { self.a = self.ror(self.a); 2 }
            0x66 => { let a = self.zp(bus); self.rmw(bus, a, Self::ror); 5 }
            0x76 => { let a = self.zpx(bus); self.rmw(bus, a, Self::ror); 6 }
            0x6e => { let a = self.abs(bus); self.rmw(bus, a, Self::ror); 6 }
            0x7e => { let a = self.abx(bus, false); self.rmw(bus, a, Self::ror); 7 }
            // INC / DEC
            0xe6 => { let a = self.zp(bus); self.rmw(bus, a, |s, v| { let r = v.wrapping_add(1); s.set_zn(r); r }); 5 }
            0xf6 => { let a = self.zpx(bus); self.rmw(bus, a, |s, v| { let r = v.wrapping_add(1); s.set_zn(r); r }); 6 }
            0xee => { let a = self.abs(bus); self.rmw(bus, a, |s, v| { let r = v.wrapping_add(1); s.set_zn(r); r }); 6 }
            0xfe => { let a = self.abx(bus, false); self.rmw(bus, a, |s, v| { let r = v.wrapping_add(1); s.set_zn(r); r }); 7 }
            0xc6 => { let a = self.zp(bus); self.rmw(bus, a, |s, v| { let r = v.wrapping_sub(1); s.set_zn(r); r }); 5 }
            0xd6 => { let a = self.zpx(bus); self.rmw(bus, a, |s, v| { let r = v.wrapping_sub(1); s.set_zn(r); r }); 6 }
            0xce => { let a = self.abs(bus); self.rmw(bus, a, |s, v| { let r = v.wrapping_sub(1); s.set_zn(r); r }); 6 }
            0xde => { let a = self.abx(bus, false); self.rmw(bus, a, |s, v| { let r = v.wrapping_sub(1); s.set_zn(r); r }); 7 }
            // register inc/dec + transfers
            0xe8 => { self.x = self.x.wrapping_add(1); self.set_zn(self.x); 2 }
            0xc8 => { self.y = self.y.wrapping_add(1); self.set_zn(self.y); 2 }
            0xca => { self.x = self.x.wrapping_sub(1); self.set_zn(self.x); 2 }
            0x88 => { self.y = self.y.wrapping_sub(1); self.set_zn(self.y); 2 }
            0xaa => { self.x = self.a; self.set_zn(self.x); 2 }
            0xa8 => { self.y = self.a; self.set_zn(self.y); 2 }
            0xba => { self.x = self.sp; self.set_zn(self.x); 2 }
            0x8a => { self.a = self.x; self.set_zn(self.a); 2 }
            0x9a => { self.sp = self.x; 2 } // TXS sets no flags
            0x98 => { self.a = self.y; self.set_zn(self.a); 2 }
            // stack
            0x48 => { self.push(bus, self.a); 3 }
            0x08 => { self.push(bus, self.p | BRK | UNU); 3 }
            0x68 => { self.a = self.pop(bus); self.set_zn(self.a); 4 }
            0x28 => { self.p = self.pop(bus) | BRK | UNU; 4 }
            // branches
            0x10 => { self.branch(bus, self.p & N == 0); 2 }
            0x30 => { self.branch(bus, self.p & N != 0); 2 }
            0x50 => { self.branch(bus, self.p & V == 0); 2 }
            0x70 => { self.branch(bus, self.p & V != 0); 2 }
            0x90 => { self.branch(bus, self.p & C == 0); 2 }
            0xb0 => { self.branch(bus, self.p & C != 0); 2 }
            0xd0 => { self.branch(bus, self.p & Z == 0); 2 }
            0xf0 => { self.branch(bus, self.p & Z != 0); 2 }
            // jumps / returns
            0x4c => { self.pc = self.abs(bus); 3 }
            0x6c => {
                let ta = self.abs(bus);
                // NMOS wrap: the high byte comes from the same page as the low byte.
                let lo = bus.read(ta) as u16;
                let hi = bus.read((ta & 0xff00) | ((ta.wrapping_add(1)) & 0x00ff)) as u16;
                self.pc = lo | (hi << 8);
                5
            }
            0x20 => {
                let lo = self.imm(bus) as u16;
                let ret = self.pc; // address of the operand's high byte, per the 6502
                self.push16(bus, ret);
                let hi = bus.read(self.pc) as u16;
                self.pc = lo | (hi << 8);
                6
            }
            0x60 => { self.pc = self.pop16(bus).wrapping_add(1); 6 }
            0x40 => { self.p = self.pop(bus) | BRK | UNU; self.pc = self.pop16(bus); 6 }
            0x00 => {
                let ret = self.pc.wrapping_add(1);
                self.push16(bus, ret);
                self.push(bus, self.p | BRK | UNU);
                self.p |= I;
                self.pc = bus.read(0xfffe) as u16 | (bus.read(0xffff) as u16) << 8;
                7
            }
            // flags
            0x18 => { self.p &= !C; 2 }
            0x38 => { self.p |= C; 2 }
            0x58 => { self.p &= !I; 2 }
            0x78 => { self.p |= I; 2 }
            0xb8 => { self.p &= !V; 2 }
            0xd8 => { self.p &= !DEC; 2 }
            0xf8 => { self.p |= DEC; 2 }
            0xea => 2,
            _ => panic!("unimplemented opcode ${:02x} at ${:04x}", op, self.pc.wrapping_sub(1)),
        }
    }
}
