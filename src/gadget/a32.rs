//! A small interpreter of 32-bit ARM: Thumb, Thumb-2 and the original (A32)
//! encoding, like [`super::a64`].

use super::fp::{self, Mode, Round};
use super::{crypto, simd, Memory};

pub(super) struct Cpu {
    pub r: [u32; 16],
    /// The vector registers, as 64-bit halves.
    d: [u64; 32],
    /// The flags of floating point, NZCV.
    float: u32,
    /// Those of sums of parts, one per byte.
    parts: u32,
    /// The address of the last exclusive load.
    exclusive: Option<u32>,
    n: bool,
    z: bool,
    c: bool,
    v: bool,
    pub thumb: bool,
    /// What is left of an `it` block.
    it: u32,
    /// The program counter as the instruction sees it.
    here: u32,
}

const SP: usize = 13;
const LR: usize = 14;
const PC: usize = 15;

fn sext(v: u32, bits: u32) -> u32 {
    (((v << (32 - bits)) as i32) >> (32 - bits)) as u32
}

/// Operations by their number in the A32 encoding, and one of Thumb.
mod op {
    pub const AND: u32 = 0;
    pub const EOR: u32 = 1;
    pub const SUB: u32 = 2;
    pub const RSB: u32 = 3;
    pub const ADD: u32 = 4;
    pub const ADC: u32 = 5;
    pub const SBC: u32 = 6;
    pub const RSC: u32 = 7;
    pub const TST: u32 = 8;
    pub const TEQ: u32 = 9;
    pub const CMP: u32 = 10;
    pub const CMN: u32 = 11;
    pub const ORR: u32 = 12;
    pub const MOV: u32 = 13;
    pub const BIC: u32 = 14;
    pub const MVN: u32 = 15;
    pub const ORN: u32 = 16;
}

/// How a load or store finds its address and what it moves.
struct Access {
    load: bool,
    size: usize,
    signed: bool,
    rt: usize,
    rn: usize,
    offset: u32,
    /// The address includes the offset; the base register is updated.
    index: bool,
    back: bool,
}

impl Cpu {
    pub fn new() -> Cpu {
        Cpu {
            r: [0; 16],
            d: [0; 32],
            float: 0,
            parts: 0,
            exclusive: None,
            n: false,
            z: false,
            c: false,
            v: false,
            thumb: false,
            it: 0,
            here: 0,
        }
    }

    #[cfg(test)]
    pub fn set_thumb(&mut self, thumb: bool) {
        self.thumb = thumb;
    }

    /// Run the function at `entry` (odd: Thumb) until it returns to `stop`.
    pub fn run(&mut self, mem: &mut impl Memory, entry: u32, stop: u32, limit: usize) -> Option<()> {
        self.jump(entry);
        self.r[LR] = stop;
        for _ in 0..limit {
            if self.r[PC] == stop {
                return Some(());
            }
            if let Some(v) = self.import(mem) {
                self.r[0] = v as u32;
                self.jump(self.r[LR]);
                continue;
            }
            self.step(mem)?;
        }
        None
    }

    fn import(&self, mem: &mut impl Memory) -> Option<u64> {
        // (no code is that high: do not look at the stack every time)
        if self.r[PC] < 0xc000_0000 {
            return None;
        }
        // four arguments in registers, the others on the stack
        let on_stack = |k: usize| load(mem, self.r[SP].wrapping_add(4 * (k as u32 - 4)), 4).unwrap_or(0);
        let args = std::array::from_fn(|k| u64::from(if k < 4 { self.r[k] } else { on_stack(k) }));
        mem.import(u64::from(self.r[PC]), args)
    }

    fn args(&self) -> [u64; 3] {
        [self.r[0], self.r[1], self.r[2]].map(u64::from)
    }

    /// Go to an address whose lowest bit selects Thumb.
    fn jump(&mut self, to: u32) {
        self.thumb = to & 1 != 0;
        self.r[PC] = if self.thumb { to & !1 } else { to & !3 };
    }

    pub fn step(&mut self, mem: &mut impl Memory) -> Option<()> {
        let pc = self.r[PC];
        if !self.thumb {
            let w = load(mem, pc, 4)?;
            self.r[PC] = pc.wrapping_add(4);
            self.here = pc.wrapping_add(8);
            return self.a32(mem, w);
        }
        let h = load(mem, pc, 2)?;
        self.here = pc.wrapping_add(4);
        // instructions of an `it` block have a condition of their own
        let block = self.it & 15 != 0;
        let run = !block || self.holds(self.it >> 4);
        if block {
            self.it = if self.it & 7 == 0 { 0 } else { self.it & 0xe0 | self.it << 1 & 0x1f };
        }
        if h >> 11 >= 0b11101 {
            let w = h << 16 | load(mem, pc.wrapping_add(2), 2)?;
            self.r[PC] = pc.wrapping_add(4);
            if run {
                self.t32(mem, w)?;
            }
        } else {
            self.r[PC] = pc.wrapping_add(2);
            if run {
                self.t16(mem, h, !block)?;
            }
        }
        Some(())
    }

    fn holds(&self, cond: u32) -> bool {
        let v = match cond >> 1 {
            0 => self.z,
            1 => self.c,
            2 => self.n,
            3 => self.v,
            4 => self.c && !self.z,
            5 => self.n == self.v,
            6 => self.n == self.v && !self.z,
            _ => return true,
        };
        v != (cond & 1 != 0)
    }

    fn nz(&mut self, v: u32) {
        self.n = v >> 31 != 0;
        self.z = v == 0;
    }

    /// `v` shifted by the amount of an instruction, and the carry.
    fn shift_imm(&self, v: u32, kind: u32, n: u32) -> (u32, bool) {
        match (kind, n) {
            (0, 0) => (v, self.c),
            (3, 0) => (v >> 1 | u32::from(self.c) << 31, v & 1 != 0),
            (1 | 2, 0) => self.shift_reg(v, kind, 32),
            _ => self.shift_reg(v, kind, n),
        }
    }

    /// `v` shifted by the amount of a register.
    fn shift_reg(&self, v: u32, kind: u32, n: u32) -> (u32, bool) {
        let n = n & 0xff;
        if n == 0 {
            return (v, self.c);
        }
        let wide = u64::from(v);
        match kind {
            0 if n > 32 => (0, false),
            0 => ((wide << n) as u32, wide << n >> 32 & 1 != 0),
            1 if n > 32 => (0, false),
            1 => ((wide >> n) as u32, wide >> (n - 1) & 1 != 0),
            2 => {
                let wide = i64::from(v as i32);
                let n = n.min(32);
                ((wide >> n) as u32, wide >> (n - 1) & 1 != 0)
            }
            _ => {
                let v = v.rotate_right(n & 31);
                (v, v >> 31 != 0)
            }
        }
    }

    fn add(&mut self, a: u32, b: u32, carry: bool, flags: bool) -> u32 {
        let sum = u64::from(a) + u64::from(b) + u64::from(carry);
        let r = sum as u32;
        if flags {
            self.nz(r);
            self.c = sum >> 32 != 0;
            self.v = (a ^ r) & (b ^ r) & 1 << 31 != 0;
        }
        r
    }

    /// `None`: the operation only sets the flags.
    fn alu(&mut self, what: u32, a: u32, (b, carry): (u32, bool), flags: bool) -> Option<u32> {
        let r = match what {
            op::AND | op::TST => a & b,
            op::EOR | op::TEQ => a ^ b,
            op::ORR => a | b,
            op::MOV => b,
            op::BIC => a & !b,
            op::MVN => !b,
            op::ORN => a | !b,
            _ => {
                let c = self.c;
                let r = match what {
                    op::SUB | op::CMP => self.add(a, !b, true, flags),
                    op::RSB => self.add(b, !a, true, flags),
                    op::ADC => self.add(a, b, c, flags),
                    op::SBC => self.add(a, !b, c, flags),
                    op::RSC => self.add(b, !a, c, flags),
                    _ => self.add(a, b, false, flags),
                };
                return (!matches!(what, op::CMP | op::CMN)).then_some(r);
            }
        };
        if flags {
            self.nz(r);
            self.c = carry;
        }
        (!matches!(what, op::TST | op::TEQ)).then_some(r)
    }

    fn call(&mut self, mem: &mut impl Memory, to: u32, back: u32) {
        match mem.call(self.args()) {
            Some(v) => self.r[0] = v as u32,
            None => {
                self.r[LR] = back;
                self.jump(to);
            }
        }
    }

    fn access(&mut self, mem: &mut impl Memory, a: Access) -> Option<()> {
        let base = if a.rn == PC { self.here & !3 } else { self.r[a.rn] };
        let moved = base.wrapping_add(a.offset);
        let at = if a.index { moved } else { base };
        if a.back && (a.rn == PC || a.rn == a.rt) || a.rt == PC && (a.size != 4 || !a.load) {
            return None;
        }
        if a.load {
            let v = load(mem, at, a.size)?;
            let v = if a.signed { sext(v, 8 * a.size as u32) } else { v };
            if a.back {
                self.r[a.rn] = moved;
            }
            if a.rt == PC {
                self.jump(v);
            } else {
                self.r[a.rt] = v;
            }
            return Some(());
        }
        mem.write(u64::from(at), &self.r[a.rt].to_le_bytes()[..a.size])?;
        if a.back {
            self.r[a.rn] = moved;
        }
        Some(())
    }

    /// Two registers at once (`ldrd`, `strd`).
    fn pair(&mut self, mem: &mut impl Memory, a: Access, second: usize) -> Option<()> {
        let base = if a.rn == PC { self.here & !3 } else { self.r[a.rn] };
        let moved = base.wrapping_add(a.offset);
        let at = if a.index { moved } else { base };
        if a.rt == PC || second == PC || a.back && (a.rn == PC || a.rn == a.rt || a.rn == second) {
            return None;
        }
        if a.load {
            let v = (load(mem, at, 4)?, load(mem, at.wrapping_add(4), 4)?);
            (self.r[a.rt], self.r[second]) = v;
        } else {
            mem.write(u64::from(at), &self.r[a.rt].to_le_bytes())?;
            mem.write(u64::from(at.wrapping_add(4)), &self.r[second].to_le_bytes())?;
        }
        if a.back {
            self.r[a.rn] = moved;
        }
        Some(())
    }

    /// Several registers, upwards from `at`.
    fn multiple(&mut self, mem: &mut impl Memory, load_them: bool, mut at: u32, list: u32) -> Option<()> {
        if list == 0 {
            return None;
        }
        for k in (0..16).filter(|k| list >> k & 1 != 0) {
            if load_them {
                let v = load(mem, at, 4)?;
                if k == PC {
                    self.jump(v);
                } else {
                    self.r[k] = v;
                }
            } else {
                if k == PC {
                    return None;
                }
                mem.write(u64::from(at), &self.r[k].to_le_bytes())?;
            }
            at = at.wrapping_add(4);
        }
        Some(())
    }

    /// Register `k` as an operand.
    fn get(&self, k: usize) -> u32 {
        if k == PC {
            self.here
        } else {
            self.r[k]
        }
    }

    /// Branch without changing between Thumb and A32.
    fn branch(&mut self, offset: u32) {
        self.r[PC] = self.here.wrapping_add(offset);
    }

    /// 16-bit Thumb.  `flags`: outside an `it` block most set the flags.
    fn t16(&mut self, mem: &mut impl Memory, h: u32, flags: bool) -> Option<()> {
        let field = |lo: u32, len: u32| h >> lo & ((1 << len) - 1);
        let reg = |lo: u32| field(lo, 3) as usize;
        let access = |load, size, signed, rt, rn, offset| Access {
            load,
            size,
            signed,
            rt,
            rn,
            offset,
            index: true,
            back: false,
        };
        match h >> 12 {
            0 | 1 => {
                let v = self.r[reg(3)];
                let r = match field(11, 2) {
                    3 => {
                        let b = if field(10, 1) != 0 { field(6, 3) } else { self.r[reg(6)] };
                        self.alu(if field(9, 1) != 0 { op::SUB } else { op::ADD }, v, (b, false), flags)
                    }
                    kind => {
                        let v = self.shift_imm(v, kind, field(6, 5));
                        self.alu(op::MOV, 0, v, flags)
                    }
                };
                self.r[reg(0)] = r?;
            }
            2 | 3 => {
                let what = [op::MOV, op::CMP, op::ADD, op::SUB][field(11, 2) as usize];
                let rd = reg(8);
                if let Some(r) = self.alu(what, self.r[rd], (field(0, 8), self.c), flags || what == op::CMP) {
                    self.r[rd] = r;
                }
            }
            4 if h >> 10 == 0b01_0000 => {
                let (rd, a, b) = (reg(0), self.r[reg(0)], self.r[reg(3)]);
                let plain = (b, self.c);
                let r = match field(6, 4) {
                    0 => self.alu(op::AND, a, plain, flags),
                    1 => self.alu(op::EOR, a, plain, flags),
                    k @ (2 | 3 | 4 | 7) => {
                        let kind = if k == 7 { 3 } else { k - 2 };
                        let v = self.shift_reg(a, kind, b);
                        self.alu(op::MOV, 0, v, flags)
                    }
                    5 => self.alu(op::ADC, a, plain, flags),
                    6 => self.alu(op::SBC, a, plain, flags),
                    8 => self.alu(op::TST, a, plain, true),
                    9 => self.alu(op::RSB, b, (0, false), flags),
                    10 => self.alu(op::CMP, a, plain, true),
                    11 => self.alu(op::CMN, a, plain, true),
                    12 => self.alu(op::ORR, a, plain, flags),
                    13 => self.alu(op::MOV, 0, (a.wrapping_mul(b), self.c), flags),
                    14 => self.alu(op::BIC, a, plain, flags),
                    _ => self.alu(op::MVN, 0, plain, flags),
                };
                if let Some(r) = r {
                    self.r[rd] = r;
                }
            }
            4 if h >> 10 == 0b01_0001 => {
                let (rd, rm) = ((field(0, 3) | field(7, 1) << 3) as usize, field(3, 4) as usize);
                let (a, b) = (self.get(rd), self.get(rm));
                if field(8, 2) == 3 && field(0, 3) != 0 {
                    return None;
                }
                match field(8, 2) {
                    0 => self.set(rd, a.wrapping_add(b)),
                    1 => {
                        self.alu(op::CMP, a, (b, false), true);
                    }
                    2 => self.set(rd, b),
                    _ if field(7, 1) != 0 => {
                        let back = self.r[PC] | 1;
                        self.call(mem, b, back);
                    }
                    _ => self.jump(b),
                }
            }
            4 => self.access(mem, access(true, 4, false, reg(8), PC, field(0, 8) << 2))?,
            5 => {
                let (load, size, signed) = [
                    (false, 4, false),
                    (false, 2, false),
                    (false, 1, false),
                    (true, 1, true),
                    (true, 4, false),
                    (true, 2, false),
                    (true, 1, false),
                    (true, 2, true),
                ][field(9, 3) as usize];
                self.access(mem, access(load, size, signed, reg(0), reg(3), self.r[reg(6)]))?;
            }
            6..=8 => {
                let size = [4, 1, 2][(h >> 12) as usize - 6];
                let offset = field(6, 5) * size;
                self.access(mem, access(field(11, 1) != 0, size as usize, false, reg(0), reg(3), offset))?;
            }
            9 => self.access(mem, access(field(11, 1) != 0, 4, false, reg(8), SP, field(0, 8) << 2))?,
            10 => {
                let base = if field(11, 1) != 0 { self.r[SP] } else { self.here & !3 };
                self.r[reg(8)] = base.wrapping_add(field(0, 8) << 2);
            }
            11 => match field(8, 4) {
                0 => {
                    let n = field(0, 7) << 2;
                    self.r[SP] = if field(7, 1) != 0 { self.r[SP].wrapping_sub(n) } else { self.r[SP].wrapping_add(n) };
                }
                // cbz, cbnz
                1 | 3 | 9 | 11 => {
                    if (self.r[reg(0)] == 0) != (field(11, 1) != 0) {
                        self.branch(field(9, 1) << 6 | field(3, 5) << 1);
                    }
                }
                2 => {
                    let v = self.r[reg(3)];
                    self.r[reg(0)] = match field(6, 2) {
                        0 => sext(v, 16),
                        1 => sext(v, 8),
                        2 => v & 0xffff,
                        _ => v & 0xff,
                    };
                }
                4 | 5 => {
                    let list = field(0, 8) | field(8, 1) << LR;
                    let at = self.r[SP].wrapping_sub(4 * list.count_ones());
                    self.multiple(mem, false, at, list)?;
                    self.r[SP] = at;
                }
                12 | 13 => {
                    let list = field(0, 8) | field(8, 1) << PC;
                    let at = self.r[SP];
                    self.r[SP] = at.wrapping_add(4 * list.count_ones());
                    self.multiple(mem, true, at, list)?;
                }
                10 => self.r[reg(0)] = reverse(self.r[reg(3)], field(6, 2))?,
                15 => {
                    if field(0, 4) != 0 {
                        self.it = field(0, 8);
                    }
                }
                _ => return None,
            },
            12 => {
                let (rn, list) = (reg(8), field(0, 8));
                let at = self.r[rn];
                let end = at.wrapping_add(4 * list.count_ones());
                if field(11, 1) != 0 {
                    self.r[rn] = end;
                    self.multiple(mem, true, at, list)?;
                } else {
                    self.multiple(mem, false, at, list)?;
                    self.r[rn] = end;
                }
            }
            13 => {
                if field(8, 4) >= 14 {
                    return None;
                }
                if self.holds(field(8, 4)) {
                    self.branch(sext(field(0, 8), 8) << 1);
                }
            }
            _ => self.branch(sext(field(0, 11), 11) << 1),
        }
        Some(())
    }

    /// Write a register; the program counter: branch in the same mode.
    fn set(&mut self, rd: usize, v: u32) {
        self.r[rd] = if rd == PC { v & if self.thumb { !1 } else { !3 } } else { v };
    }

    /// 32-bit Thumb.
    fn t32(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let reg = |lo: u32| field(lo, 4) as usize;
        // vector instructions, as the original encoding has them
        if w >> 24 & 0xef == 0xef {
            return self.vector(field(0, 24) | field(28, 1) << 24);
        }
        if w >> 24 == 0xf9 && !bit(20) {
            return self.vector_load(mem, field(0, 24));
        }
        if w >> 28 == 15 && field(26, 2) == 3 {
            return self.newer(w);
        }
        if w >> 28 == 14 && field(26, 2) == 3 && field(24, 2) != 3 && matches!(field(8, 4), 9..=11) {
            return self.vector_move(mem, w);
        }
        let (rn, rd, rm) = (reg(16), reg(8), reg(0));
        match (field(27, 2), field(25, 2), bit(15)) {
            // several registers
            (1, 0, _) if !bit(22) => {
                let list = field(0, 16);
                let size = 4 * list.count_ones();
                let base = self.r[rn];
                let (at, end) = match field(23, 2) {
                    1 => (base, base.wrapping_add(size)),
                    2 => (base.wrapping_sub(size), base.wrapping_sub(size)),
                    _ => return None,
                };
                if rn == PC || bit(21) && list >> rn & 1 != 0 {
                    return None;
                }
                self.multiple(mem, bit(20), at, list)?;
                if bit(21) {
                    self.r[rn] = end;
                }
            }
            (1, 0, _) => {
                let (index, back) = (bit(24), bit(21));
                if !index && !back {
                    if !bit(23) {
                        // ldrex, strex
                        let at = self.r[rn].wrapping_add(field(0, 8) << 2);
                        if rn == PC || bit(20) && rd != PC {
                            return None;
                        }
                        return self.exclusive(mem, at, bit(20), 4, false, [rd, reg(12), PC], rn);
                    }
                    let (kind, pair) = (field(4, 4), field(4, 2) == 3);
                    if kind > 3 && rn != PC {
                        let size = [1, 2, 4, 8][field(4, 2) as usize];
                        if kind == 6 || kind == 11 || !pair && rd != PC {
                            return None;
                        }
                        let rt = reg(12);
                        if field(6, 2) == 2 {
                            // lda, stl
                            let a = Access {
                                load: bit(20),
                                size,
                                signed: false,
                                rt,
                                rn,
                                offset: 0,
                                index: true,
                                back: false,
                            };
                            return if rt == PC || rm != PC { None } else { self.access(mem, a) };
                        }
                        if bit(20) && rm != PC {
                            return None;
                        }
                        return self.exclusive(mem, self.r[rn], bit(20), size, pair, [rm, rt, rd], rn);
                    }
                    // tbb, tbh
                    if w & 0xfff0_ffe0 != 0xe8d0_f000 {
                        return None;
                    }
                    let size = 1 << field(4, 1);
                    let at = self.get(rn).wrapping_add(self.r[rm].wrapping_mul(size));
                    let n = load(mem, at, size as usize)?;
                    self.branch(n << 1);
                    return Some(());
                }
                let n = field(0, 8) << 2;
                let offset = if bit(23) { n } else { n.wrapping_neg() };
                let a = Access { load: bit(20), size: 4, signed: false, rt: reg(12), rn, offset, index, back };
                self.pair(mem, a, rd)?;
            }
            // shifted register
            (1, 1, false) => {
                let v = self.shift_imm(self.r[rm], field(4, 2), field(12, 3) << 2 | field(6, 2));
                if field(20, 5) == 12 && !bit(4) {
                    self.r[rd] = join(self.r[rn], v.0, bit(5));
                    return (rd != PC && rn != PC && rm != PC).then_some(());
                }
                self.t32_data(field(21, 4), rn, rd, v, bit(20))?;
            }
            // modified immediate
            (2, k, false) if k & 1 == 0 => {
                let imm = field(26, 1) << 11 | field(12, 3) << 8 | field(0, 8);
                let byte = imm & 0xff;
                let v = match imm >> 8 {
                    0 => (byte, self.c),
                    1 => (byte << 16 | byte, self.c),
                    2 => (byte << 24 | byte << 8, self.c),
                    3 => (byte * 0x0101_0101, self.c),
                    _ => {
                        let v = (0x80 | imm & 0x7f).rotate_right(imm >> 7);
                        (v, v >> 31 != 0)
                    }
                };
                self.t32_data(field(21, 4), rn, rd, v, bit(20))?;
            }
            // plain immediate
            (2, _, false) => {
                let imm = field(26, 1) << 11 | field(12, 3) << 8 | field(0, 8);
                let base = if rn == PC { self.here & !3 } else { self.r[rn] };
                let lsb = field(12, 3) << 2 | field(6, 2);
                if rd == PC || field(20, 5) >= 16 && (bit(26) || bit(5)) {
                    return None;
                }
                if matches!(field(20, 5), 16 | 18 | 24 | 26) {
                    if rn == PC || field(20, 5) & 2 != 0 && lsb == 0 && field(4, 1) != 0 {
                        return None;
                    }
                    let (v, unsigned) = (self.r[rn], bit(23));
                    let n = field(0, 5) + u32::from(!unsigned);
                    self.r[rd] = if bit(21) && lsb == 0 {
                        halves(v, |x| limit(i64::from(sext(x, 16) as i32), n, unsigned))
                    } else {
                        let v = self.shift_imm(v, field(20, 2), lsb).0;
                        limit(i64::from(v as i32), n, unsigned)
                    };
                    return Some(());
                }
                self.r[rd] = match field(20, 5) {
                    0 => base.wrapping_add(imm),
                    10 => base.wrapping_sub(imm),
                    4 => field(16, 4) << 12 | imm,
                    12 => self.r[rd] & 0xffff | field(16, 4) << 28 | imm << 16,
                    20 => bits(self.r[rn], lsb, field(0, 5) + 1, true)?,
                    22 => insert(self.r[rd], if rn == PC { 0 } else { self.r[rn] }, lsb, field(0, 5))?,
                    28 => bits(self.r[rn], lsb, field(0, 5) + 1, false)?,
                    _ => return None,
                };
            }
            (2, _, true) => {
                let s = field(26, 1);
                let (j1, j2) = (field(13, 1), field(11, 1));
                let far = {
                    let (i1, i2) = (!(j1 ^ s) & 1, !(j2 ^ s) & 1);
                    sext(s << 24 | i1 << 23 | i2 << 22 | field(16, 10) << 12 | field(0, 11) << 1, 25)
                };
                match (bit(14), bit(12)) {
                    (false, false) if field(23, 3) != 7 => {
                        if self.holds(field(22, 4)) {
                            let near = s << 20 | j2 << 19 | j1 << 18 | field(16, 6) << 12 | field(0, 11) << 1;
                            self.branch(sext(near, 21));
                        }
                    }
                    // hints and barriers, clrex
                    (false, false) if matches!(w >> 16, 0xf3af | 0xf3bf) => {
                        if w >> 4 == 0xf3b_f8f2 {
                            self.exclusive = None;
                        }
                    }
                    // mrs, msr of the flags
                    (false, false) if w & 0xffff_f0ff == 0xf3ef_8000 && !matches!(rd, SP | PC) => {
                        self.r[rd] = self.status()
                    }
                    (false, false) if w & 0xfff0_ffff == 0xf380_8800 && !matches!(rn, SP | PC) => {
                        self.set_status(self.r[rn])
                    }
                    (false, false) => return None,
                    (false, true) => self.branch(far),
                    (true, false) if bit(0) => return None,
                    (true, thumb) => {
                        let to = self.here.wrapping_add(far);
                        let back = self.r[PC] | 1;
                        self.call(mem, if thumb { to | 1 } else { to & !3 }, back);
                    }
                }
            }
            (3, 0, _) => {
                // vector load and store
                if !bit(20) && bit(24) || field(21, 2) == 3 || bit(24) && bit(22) {
                    return None;
                }
                let (index, offset, back) = if rn == PC {
                    (true, if bit(23) { field(0, 12) } else { field(0, 12).wrapping_neg() }, false)
                } else if bit(23) {
                    (true, field(0, 12), false)
                } else if bit(11) {
                    let n = field(0, 8);
                    if !bit(10) && !bit(8) {
                        return None;
                    }
                    (bit(10), if bit(9) { n } else { n.wrapping_neg() }, bit(8))
                } else if field(6, 5) == 0 {
                    (true, self.r[rm] << field(4, 2), false)
                } else {
                    return None;
                };
                let (load, size, rt) = (bit(20), 1 << field(21, 2), reg(12));
                let user = !bit(23) && rn != PC && field(8, 4) == 14;
                if load && rt == PC && size != 4 && !back && !user {
                    return Some(()); // preload
                }
                self.access(mem, Access { load, size, signed: bit(24), rt, rn, offset, index, back })?;
            }
            // registers
            (3, 1, _) if !bit(24) => {
                if field(12, 4) != 15 || rd == PC {
                    return None;
                }
                let v = self.r[rm];
                match (bit(23), field(4, 4)) {
                    (false, 0) => {
                        let v = self.shift_reg(self.r[rn], field(21, 2), v);
                        self.r[rd] = self.alu(op::MOV, 0, v, bit(20))?;
                    }
                    (false, 8..=11) if matches!(field(20, 3), 2 | 3) => {
                        let v = v.rotate_right(field(4, 2) * 8);
                        self.r[rd] = extend_both(v, if rn == PC { 0 } else { self.r[rn] }, !bit(20));
                    }
                    (true, k @ (0..=2 | 4..=6)) if rn != PC => {
                        let what = [4, 0, 1, 9, 7, 3, 2, 9][field(20, 3) as usize];
                        self.r[rd] = self.parts(what, (k & 3) + 1, k & 4 != 0, self.r[rn], v)?;
                    }
                    (true, k @ 8..=11) if field(20, 3) == 0 && rn != PC => {
                        self.r[rd] = add_limited(v, self.r[rn], k & 1 != 0, k & 2 != 0);
                    }
                    (true, 8) if field(20, 3) == 2 && rn != PC => self.r[rd] = self.select(self.r[rn], v),
                    (false, 8..=11) => {
                        self.r[rd] = extend(v.rotate_right(field(4, 2) * 8), field(20, 3))?.wrapping_add(if rn == PC {
                            0
                        } else {
                            self.r[rn]
                        });
                    }
                    (true, k @ 8..=11) if field(20, 3) == 1 => {
                        self.r[rd] = if k == 10 { v.reverse_bits() } else { reverse(v, k & 3)? };
                    }
                    (true, 8) if field(20, 3) == 3 => self.r[rd] = v.leading_zeros(),
                    (true, k @ 8..=10) if field(20, 3) & 6 == 4 && rn != PC && rm != PC => {
                        self.r[rd] = checksum(self.r[rn], v, 8 << (k & 3), bit(20));
                    }
                    _ => return None,
                }
            }
            (3, 1, _) => {
                let (a, b, high) = (self.r[rn], self.r[rm], reg(12));
                if !bit(23) {
                    let more = if high == PC { 0 } else { self.r[high] };
                    self.r[rd] = match (field(20, 3), field(4, 4)) {
                        (0, 0) => a.wrapping_mul(b).wrapping_add(more),
                        (0, 1) => self.r[high].wrapping_sub(a.wrapping_mul(b)),
                        (1, k @ 0..=3) => (half(a, k >> 1) * half(b, k & 1)).wrapping_add(i64::from(more)) as u32,
                        (k @ (2 | 4), x @ (0 | 1)) => {
                            twice(a, b, x == 1, k == 4).wrapping_add(more as i32 as i64) as u32
                        }
                        (3, k @ (0 | 1)) => {
                            let p = i64::from(a as i32) * i64::from(sext(b >> (16 * k) & 0xffff, 16) as i32);
                            ((p >> 16) as u32).wrapping_add(more)
                        }
                        (7, 0) => distance(a, b).wrapping_add(more),
                        (5, k @ (0 | 1)) => upper(a, b, more, k == 1, false),
                        (6, k @ (0 | 1)) if high != PC => upper(a, b, more, k == 1, true),
                        _ => return None,
                    };
                    return Some(());
                }
                match (field(20, 3), field(4, 4)) {
                    (k, _) if if k & 1 == 0 || k == 5 { high == rd } else { high != PC } => return None,
                    (1, 15) => self.r[rd] = divide(a, b, true),
                    (3, 15) => self.r[rd] = divide(a, b, false),
                    (0, 0) => self.long(high, rd, a, b, true, false),
                    (2, 0) => self.long(high, rd, a, b, false, false),
                    (4, 0) => self.long(high, rd, a, b, true, true),
                    (6, 0) => self.long(high, rd, a, b, false, true),
                    (6, 6) => self.accumulate(high, rd, a, b),
                    (4, k @ 8..=11) => self.long_add(high, rd, half(a, k >> 1 & 1) * half(b, k & 1)),
                    (k @ (4 | 5), x @ (12 | 13)) if k == 4 || high != PC => {
                        self.long_add(high, rd, twice(a, b, x == 13, k == 5));
                    }
                    _ => return None,
                }
            }
            // barriers, as they were once written
            (1, 3, _) if matches!(w & 0xffff_0fff, 0xee07_0f95 | 0xee07_0fba | 0xee07_0f9a) => {}
            // the thread's own memory
            (1, 3, _) if w & 0xffff_0fff == 0xee1d_0f70 && reg(12) != PC => self.r[reg(12)] = mem.thread() as u32,
            _ => return None,
        }
        Some(())
    }

    /// The data operations of 32-bit Thumb, by their number there.
    fn t32_data(&mut self, what: u32, rn: usize, rd: usize, v: (u32, bool), flags: bool) -> Option<()> {
        let test = rd == PC && flags;
        let what = match what {
            0 if test => op::TST,
            0 => op::AND,
            1 => op::BIC,
            2 if rn == PC => op::MOV,
            2 => op::ORR,
            3 if rn == PC => op::MVN,
            3 => op::ORN,
            4 if test => op::TEQ,
            4 => op::EOR,
            8 if test => op::CMN,
            8 => op::ADD,
            10 => op::ADC,
            11 => op::SBC,
            13 if test => op::CMP,
            13 => op::SUB,
            14 => op::RSB,
            _ => return None,
        };
        if let Some(r) = self.alu(what, self.r[rn], v, flags) {
            if rd == PC {
                return None;
            }
            self.r[rd] = r;
        }
        Some(())
    }

    /// 64-bit products.
    fn long(&mut self, low: usize, high: usize, a: u32, b: u32, signed: bool, add: bool) {
        let p = if signed { (i64::from(a as i32) * i64::from(b as i32)) as u64 } else { u64::from(a) * u64::from(b) };
        let old = u64::from(self.r[high]) << 32 | u64::from(self.r[low]);
        let p = if add { p.wrapping_add(old) } else { p };
        (self.r[low], self.r[high]) = (p as u32, (p >> 32) as u32);
    }

    fn long_add(&mut self, low: usize, high: usize, p: i64) {
        let old = u64::from(self.r[high]) << 32 | u64::from(self.r[low]);
        let p = old.wrapping_add(p as u64);
        (self.r[low], self.r[high]) = (p as u32, (p >> 32) as u32);
    }

    fn status(&self) -> u32 {
        [self.n, self.z, self.c, self.v].iter().fold(0, |r, f| r << 1 | u32::from(*f)) << 28 | self.parts << 16
    }

    fn set_status(&mut self, v: u32) {
        (self.n, self.z, self.c, self.v) = (v >> 31 != 0, v >> 30 & 1 != 0, v >> 29 & 1 != 0, v >> 28 & 1 != 0);
    }

    /// Exclusive loads and stores; `r`: the result, and what is moved.
    #[allow(clippy::too_many_arguments)]
    fn exclusive(
        &mut self,
        mem: &mut impl Memory,
        at: u32,
        load_it: bool,
        size: usize,
        pair: bool,
        r: [usize; 3],
        base: usize,
    ) -> Option<()> {
        let [result, first, second] = r;
        let size = size.min(4);
        if first == PC || pair && second == PC || load_it && pair && first == second {
            return None;
        }
        if load_it {
            let next = if pair { load(mem, at.wrapping_add(4), 4)? } else { 0 };
            self.r[first] = load(mem, at, size)?;
            if pair {
                self.r[second] = next;
            }
            self.exclusive = Some(at);
            return Some(());
        }
        if result == PC || result == first || result == base || pair && result == second {
            return None;
        }
        let done = self.exclusive.take() == Some(at);
        if done {
            mem.write(u64::from(at), &self.r[first].to_le_bytes()[..size])?;
            if pair {
                mem.write(u64::from(at.wrapping_add(4)), &self.r[second].to_le_bytes())?;
            }
        }
        self.r[result] = u32::from(!done);
        Some(())
    }

    /// Sums and differences of the parts of two registers.  `what`: as in
    /// A32; `how`: plain (1), limited (2), halved (3).
    fn parts(&mut self, what: u32, how: u32, unsigned: bool, a: u32, b: u32) -> Option<u32> {
        let size = if what < 4 { 16 } else { 8 };
        // (crossed: the other half of `b`)
        let crossed = matches!(what, 1 | 2);
        let (mut r, mut flags) = (0, 0);
        for k in 0..32 / size {
            let part = |v: u32, k: u32| {
                let v = v >> (k * size) & (u32::MAX >> (32 - size));
                if unsigned {
                    i64::from(v)
                } else {
                    i64::from(sext(v, size) as i32)
                }
            };
            let subtract = match what {
                0 | 4 => false,
                1 => k == 0,
                2 => k == 1,
                3 | 7 => true,
                _ => return None,
            };
            let (x, y) = (part(a, k), part(b, if crossed { 1 - k } else { k }));
            let v = if subtract { x - y } else { x + y };
            let carry = if unsigned && !subtract { v >> size != 0 } else { v >= 0 };
            if carry {
                flags |= (if size == 16 { 3 } else { 1 }) << (k * size / 8);
            }
            let v = match how {
                1 => v as u32,
                2 => limit(v, size, unsigned),
                3 => (v >> 1) as u32,
                _ => return None,
            };
            r |= (v & (u32::MAX >> (32 - size))) << (k * size);
        }
        if how == 1 {
            self.parts = flags;
        }
        Some(r)
    }

    /// `sel`
    fn select(&self, a: u32, b: u32) -> u32 {
        let mask = (0..4).filter(|k| self.parts >> k & 1 != 0).fold(0, |m, k| m | 0xff << (8 * k));
        a & mask | b & !mask
    }

    /// `umaal`
    fn accumulate(&mut self, low: usize, high: usize, a: u32, b: u32) {
        let p = u64::from(a) * u64::from(b) + u64::from(self.r[low]) + u64::from(self.r[high]);
        (self.r[low], self.r[high]) = (p as u32, (p >> 32) as u32);
    }

    /// The original encoding.
    fn a32(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let reg = |lo: u32| field(lo, 4) as usize;
        if w >> 28 == 15 {
            // blx, preload
            if field(25, 3) == 5 {
                let to = self.here.wrapping_add(sext(field(0, 24), 24) << 2 | field(24, 1) << 1);
                let back = self.r[PC];
                self.call(mem, to | 1, back);
                return Some(());
            }
            if field(26, 2) == 3 {
                return self.newer(w);
            }
            if field(25, 3) == 1 {
                return self.vector(field(0, 25));
            }
            if w >> 24 == 0xf4 && !bit(20) {
                return self.vector_load(mem, field(0, 24));
            }
            if w == 0xf57f_f01f {
                self.exclusive = None;
                return Some(());
            }
            // barriers, preload
            let barrier = w & 0xffff_ff80 == 0xf57f_f000 && matches!(field(4, 3), 4..=6);
            let preload = matches!(w & 0xfd70_f000, 0xf550_f000 | 0xf510_f000 | 0xf450_f000);
            return (barrier || preload && (!bit(25) || !bit(4))).then_some(());
        }
        if !self.holds(w >> 28) {
            return Some(());
        }
        let (rn, rd, rs, rm) = (reg(16), reg(12), reg(8), reg(0));
        match field(25, 3) {
            0 if bit(4) && bit(7) => {
                if field(5, 2) == 0 {
                    if bit(24) && bit(23) && w & 0xc00 == 0xc00 {
                        // ldrex, strex; lda, stl
                        let (size, pair) = [(4, false), (8, true), (1, false), (2, false)][field(21, 2) as usize];
                        let at = self.get(rn);
                        if rn == PC || field(8, 2) == 1 {
                            return None;
                        }
                        if field(8, 2) == 0 {
                            let rt = if bit(20) { rd } else { rm };
                            let a = Access {
                                load: bit(20),
                                size,
                                signed: false,
                                rt,
                                rn,
                                offset: 0,
                                index: true,
                                back: false,
                            };
                            let other = if bit(20) { rm } else { rd };
                            return if pair || rt == PC || other != PC { None } else { self.access(mem, a) };
                        }
                        let first = if bit(20) { rd } else { rm };
                        if pair && (first & 1 != 0 || first == LR) || bit(20) && rm != PC {
                            return None;
                        }
                        let second = if pair { first + 1 } else { PC };
                        return self.exclusive(mem, at, bit(20), size, pair, [rd, first, second], rn);
                    }
                    if bit(24) || [rn, rd, rs, rm].contains(&PC) || field(21, 3) == 0 && rd != 0 {
                        return None;
                    }
                    let (a, b) = (self.r[rm], self.r[rs]);
                    match field(21, 3) {
                        k @ (0 | 1) => {
                            let v = a.wrapping_mul(b).wrapping_add(if k == 1 { self.r[rd] } else { 0 });
                            self.r[rn] = v;
                            if bit(20) {
                                self.nz(v);
                            }
                        }
                        2 | 4.. if rd == rn => return None,
                        2 if !bit(20) => self.accumulate(rd, rn, a, b),
                        3 if !bit(20) => self.r[rn] = self.r[rd].wrapping_sub(a.wrapping_mul(b)),
                        k if k >= 4 => {
                            self.long(rd, rn, a, b, k >= 6, k & 1 != 0);
                            if bit(20) {
                                self.n = self.r[rn] >> 31 != 0;
                                self.z = self.r[rn] | self.r[rd] == 0;
                            }
                        }
                        _ => return None,
                    }
                    return Some(());
                }
                if !bit(22) && rs != 0 {
                    return None;
                }
                let n = if bit(22) { field(8, 4) << 4 | field(0, 4) } else { self.get(rm) };
                let offset = if bit(23) { n } else { n.wrapping_neg() };
                let (index, back) = (bit(24), !bit(24) || bit(21));
                // (`ldrd` has no form for unprivileged access)
                if !bit(24) && bit(21) && !bit(20) && bit(6) {
                    return None;
                }
                let a = |load, size, signed| Access { load, size, signed, rt: rd, rn, offset, index, back };
                match (bit(20), field(5, 2)) {
                    (load, 1) => self.access(mem, a(load, 2, false))?,
                    (true, k) => self.access(mem, a(true, k as usize - 1, true))?,
                    (false, _) if rd & 1 != 0 => return None,
                    (false, k) => self.pair(mem, a(k == 2, 4, false), rd + 1)?,
                }
            }
            k @ (0 | 1) => {
                let what = field(21, 4);
                if !bit(20) && what & 12 == 8 {
                    let first = [self.get(rm), self.get(rs), self.get(rd)];
                    match (k, w & 0x0fff_fff0, field(20, 8)) {
                        // products of halves
                        (0, ..) if w & 0x90 == 0x80 => {
                            let (a, b, more) = (first[0], first[1], first[2]);
                            let (x, y) = (field(5, 1), field(6, 1));
                            let kind = field(21, 2);
                            if rn == PC
                                || rm == PC
                                || rs == PC
                                || rd == PC
                                || (kind == 3 || kind == 1 && x == 1) && rd != 0
                            {
                                return None;
                            }
                            let slow = ((i64::from(a as i32) * half(b, y)) >> 16) as u32;
                            match (kind, x) {
                                (0, _) => self.r[rn] = (half(a, x) * half(b, y)).wrapping_add(i64::from(more)) as u32,
                                (1, 0) => self.r[rn] = slow.wrapping_add(more),
                                (1, _) => self.r[rn] = slow,
                                (2, _) if rn != rd => self.long_add(rd, rn, half(a, x) * half(b, y)),
                                (3, _) => self.r[rn] = (half(a, x) * half(b, y)) as u32,
                                _ => return None,
                            }
                        }
                        // qadd, qsub, qdadd, qdsub
                        (0, ..) if w & 0xff0 == 0x50 => {
                            if rn == PC || rm == PC || rd == PC {
                                return None;
                            }
                            self.r[rd] = add_limited(first[0], self.r[rn], bit(22), bit(21));
                        }
                        (0, 0x010f_0000, _) if rd != PC && rm == 0 => self.r[rd] = self.status(),
                        (0, x, _) if x & 0x0ff3_fff0 == 0x0120_f000 && field(18, 2) == 2 && rm != PC => {
                            self.set_status(first[0]);
                        }
                        // crc32, crc32c
                        (0, x, _) if x & 0xdf0 == 0x40 && field(21, 2) < 3 => {
                            if [rn, rd, rm].contains(&PC) {
                                return None;
                            }
                            self.r[rd] = checksum(self.r[rn], first[0], 8 << field(21, 2), bit(9));
                        }
                        (0, 0x012f_ff10, _) => {
                            let to = self.get(rm);
                            self.jump(to);
                        }
                        (0, 0x012f_ff30, _) => {
                            let (to, back) = (self.get(rm), self.r[PC]);
                            self.call(mem, to, back);
                        }
                        (0, x, _) if x & 0x0fff_0ff0 == 0x016f_0f10 && rd != PC => {
                            self.r[rd] = self.get(rm).leading_zeros();
                        }
                        (1, _, 0x30) if rd != PC => self.r[rd] = field(16, 4) << 12 | field(0, 12),
                        (1, _, 0x34) if rd != PC => {
                            self.r[rd] = self.r[rd] & 0xffff | field(16, 4) << 28 | field(0, 12) << 16;
                        }
                        (1, 0x0320_f000, _) => {}
                        _ => return None,
                    }
                    return Some(());
                }
                let v = if k == 1 {
                    let (v, n) = (field(0, 8), field(8, 4) * 2);
                    let v = v.rotate_right(n);
                    (v, if n == 0 { self.c } else { v >> 31 != 0 })
                } else if bit(4) {
                    if [rn, rd, rs, rm].contains(&PC) {
                        return None;
                    }
                    self.shift_reg(self.r[rm], field(5, 2), self.r[rs])
                } else {
                    self.shift_imm(self.get(rm), field(5, 2), field(7, 5))
                };
                if rd == PC && bit(20) && what & 12 != 8 {
                    return None;
                }
                // fields that have to be zero
                if what & 12 == 8 && rd != 0 || matches!(what, op::MOV | op::MVN) && rn != 0 {
                    return None;
                }
                if let Some(r) = self.alu(what, self.get(rn), v, bit(20)) {
                    if rd == PC {
                        self.jump(r);
                    } else {
                        self.r[rd] = r;
                    }
                }
            }
            3 if bit(4) => {
                if rn == PC && field(23, 2) == 2 {
                    return None;
                }
                let v = self.get(rm);
                match (field(20, 5), field(5, 3)) {
                    // extend
                    (k @ (8 | 12), 3) if field(8, 2) == 0 && rd != PC => {
                        let a = if rn == PC { 0 } else { self.r[rn] };
                        self.r[rd] = extend_both(v.rotate_right(field(10, 2) * 8), a, k == 8);
                    }
                    (k @ 8..=15, 3) if field(8, 2) == 0 && rd != PC => {
                        let kind = [2, 9, 4, 0, 3, 9, 5, 1][k as usize - 8];
                        let a = if rn == PC { 0 } else { self.r[rn] };
                        self.r[rd] = extend(v.rotate_right(field(10, 2) * 8), kind)?.wrapping_add(a);
                    }
                    (11 | 15, 1 | 5) if rs != PC || rn != PC => return None,
                    (11, 1) if rd != PC => self.r[rd] = reverse(v, 0)?,
                    (11, 5) if rd != PC => self.r[rd] = reverse(v, 1)?,
                    (15, 1) if rd != PC => self.r[rd] = v.reverse_bits(),
                    (15, 5) if rd != PC => self.r[rd] = reverse(v, 3)?,
                    (k @ (17 | 19), 0) if rd == PC => self.r[rn] = divide(v, self.get(rs), k == 17),
                    (k @ (26 | 27 | 30 | 31), 2 | 6) if rd != PC => {
                        self.r[rd] = bits(v, field(7, 5), field(16, 5) + 1, k < 28)?;
                    }
                    // sums of parts
                    (k @ (1..=3 | 5..=7), what @ (0..=4 | 7)) if rn != PC && rd != PC && rm != PC && rs == PC => {
                        self.r[rd] = self.parts(what, k & 3, k & 4 != 0, self.r[rn], v)?;
                    }
                    (8, 5) if rn != PC && rd != PC && rm != PC && rs == PC => self.r[rd] = self.select(self.r[rn], v),
                    // pkhbt, pkhtb
                    (8, what) if what & 1 == 0 && rn != PC && rd != PC && rm != PC => {
                        let v = self.shift_imm(v, field(5, 2), field(7, 5)).0;
                        self.r[rd] = join(self.r[rn], v, bit(6));
                    }
                    // ssat, usat
                    (k @ (10 | 14), 1) if rd != PC && rm != PC && rs == PC => {
                        let unsigned = k == 14;
                        let n = field(16, 4) + u32::from(!unsigned);
                        self.r[rd] = halves(v, |x| limit(i64::from(sext(x, 16) as i32), n, unsigned));
                    }
                    (k @ (10 | 11 | 14 | 15), what) if what & 1 == 0 && rd != PC && rm != PC => {
                        let unsigned = k > 11;
                        let v = self.shift_imm(v, field(5, 2), field(7, 5)).0;
                        self.r[rd] = limit(i64::from(v as i32), field(16, 5) + u32::from(!unsigned), unsigned);
                    }
                    (k @ (16 | 20), what @ 0..=3) if rn != PC && rm != PC && rs != PC => {
                        let p = twice(v, self.r[rs], what & 1 != 0, what > 1);
                        if k == 16 {
                            self.r[rn] = p.wrapping_add(if rd == PC { 0 } else { i64::from(self.r[rd]) }) as u32;
                        } else if rn != rd && rd != PC {
                            self.long_add(rd, rn, p);
                        } else {
                            return None;
                        }
                    }
                    (24, 0) if rn != PC && rm != PC && rs != PC => {
                        self.r[rn] = distance(v, self.r[rs]).wrapping_add(if rd == PC { 0 } else { self.r[rd] });
                    }
                    // smmul, smmla, smmls
                    (21, k @ (0 | 1 | 6 | 7)) if k < 6 || rd != PC => {
                        let more = if rd == PC { 0 } else { self.r[rd] };
                        self.r[rn] = upper(v, self.get(rs), more, k & 1 != 0, k > 5);
                    }
                    (28 | 29, 0 | 4) if rd != PC => {
                        let v = if rm == PC { 0 } else { v };
                        self.r[rd] = insert(self.r[rd], v, field(7, 5), field(16, 5))?;
                    }
                    _ => return None,
                }
            }
            k @ (2 | 3) => {
                let n = if k == 2 { field(0, 12) } else { self.shift_imm(self.get(rm), field(5, 2), field(7, 5)).0 };
                let offset = if bit(23) { n } else { n.wrapping_neg() };
                let index = bit(24);
                // (without privileges: the same here, but never a jump)
                if !index && bit(21) && rd == PC {
                    return None;
                }
                let size = if bit(22) { 1 } else { 4 };
                let back = !index || bit(21);
                self.access(mem, Access { load: bit(20), size, signed: false, rt: rd, rn, offset, index, back })?;
            }
            4 => {
                let list = field(0, 16);
                let size = 4 * list.count_ones();
                let base = self.r[rn];
                if bit(22) || rn == PC || bit(21) && list >> rn & 1 != 0 {
                    return None;
                }
                let end = if bit(23) { base.wrapping_add(size) } else { base.wrapping_sub(size) };
                let low = if bit(23) { base } else { end };
                let at = if bit(24) == bit(23) { low.wrapping_add(4) } else { low };
                if bit(21) {
                    // (the base is not in the list)
                    self.r[rn] = end;
                }
                self.multiple(mem, bit(20), at, list)?;
            }
            5 => {
                let offset = sext(field(0, 24), 24) << 2;
                if bit(24) {
                    let (to, back) = (self.here.wrapping_add(offset), self.r[PC]);
                    self.call(mem, to, back);
                } else {
                    self.branch(offset);
                }
            }
            6 | 7 if matches!(field(8, 4), 9..=11) && field(24, 4) != 15 => self.vector_move(mem, w)?,
            7 if matches!(w & 0x0fff_0fff, 0x0e07_0f95 | 0x0e07_0fba | 0x0e07_0f9a) => {}
            7 if w & 0x0fff_0fff == 0x0e1d_0f70 && rd != PC => self.r[rd] = mem.thread() as u32,
            _ => return None,
        }
        Some(())
    }

    /// Vector register `k`: one half, or two if `full`.
    fn q(&self, k: usize, full: bool) -> Option<u128> {
        match full {
            true if k & 1 != 0 => None,
            true => Some(u128::from(self.d[k + 1]) << 64 | u128::from(self.d[k])),
            false => Some(u128::from(self.d[k])),
        }
    }

    fn set_q(&mut self, k: usize, full: bool, v: u128) -> Option<()> {
        if full {
            if k & 1 != 0 {
                return None;
            }
            self.d[k + 1] = (v >> 64) as u64;
        }
        self.d[k] = v as u64;
        Some(())
    }

    /// `vld1` to `vld4`, `vst1` to `vst4`
    fn vector_load(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (rn, rm) = (field(16, 4) as usize, field(0, 4) as usize);
        let first = (field(12, 4) | field(22, 1) << 4) as usize;
        let load_it = bit(21);
        if rn == PC {
            return None;
        }
        let base = self.r[rn];
        let bytes = if bit(23) {
            let (kinds, size, align) = (field(8, 2) as usize + 1, field(10, 2), field(4, 4));
            if size == 3 {
                // the same value in all lanes
                let (scale, step) = (field(6, 2), 1 + field(5, 1) as usize);
                // (four aligned words)
                let scale = if scale == 3 && kinds == 4 && bit(4) { 2 } else { scale };
                if !load_it || scale == 3 || bit(4) && (kinds == 3 || kinds == 1 && scale == 0) {
                    return None;
                }
                let bytes = 1usize << scale;
                for n in 0..kinds {
                    let v = load(mem, base.wrapping_add((n * bytes) as u32), bytes)?;
                    let v = simd::repeat(u64::from(v), 8 << scale) as u64;
                    if kinds > 1 {
                        *self.d.get_mut(first + n * step)? = v;
                    } else {
                        self.d.get_mut(first..first + step)?.fill(v);
                    }
                }
                kinds * bytes
            } else {
                // one lane (the low bits tell the alignment)
                let k = align >> (size + 1);
                let step = if size > 0 && align >> size & 1 != 0 { 2 } else { 1 };
                let low = align & ((1 << size) - 1);
                let known = match (kinds, size) {
                    (1, _) => align >> size & 1 == 0 && (size < 2 || matches!(low, 0 | 3)),
                    (2, 2) => low & 2 == 0,
                    (3, 0) => align & 1 == 0,
                    (3, _) => low == 0,
                    (4, 2) => low != 3,
                    _ => true,
                };
                if !known || first + (kinds - 1) * step > 31 {
                    return None;
                }
                let bytes = 1usize << size;
                for n in 0..kinds {
                    let (d, at) = (&mut self.d[first + n * step], base.wrapping_add((n * bytes) as u32));
                    let v = u128::from(*d);
                    if load_it {
                        *d = simd::with_lane(v, 8 << size, k, u64::from(load(mem, at, bytes)?)) as u64;
                    } else {
                        mem.write(u64::from(at), &simd::lane(v, 8 << size, k).to_le_bytes()[..bytes])?;
                    }
                }
                kinds * bytes
            }
        } else {
            // groups, registers in a group, and the distance between those
            let (groups, kinds, step) = match field(8, 4) {
                0 => (1, 4, 1),
                1 => (1, 4, 2),
                2 => (4, 1, 1),
                3 => (2, 2, 2),
                4 => (1, 3, 1),
                5 => (1, 3, 2),
                6 => (3, 1, 1),
                7 => (1, 1, 1),
                8 => (1, 2, 1),
                9 => (1, 2, 2),
                10 => (2, 1, 1),
                _ => return None,
            };
            let (align, scale) = (field(4, 2), field(6, 2));
            let known = match field(8, 4) {
                4..=7 => align < 2,
                8..=10 => align < 3,
                _ => true,
            };
            if !known || kinds > 1 && scale == 3 || first + (kinds - 1) * step + groups - 1 > 31 {
                return None;
            }
            let size = 1usize << scale;
            for group in 0..groups {
                let start = base.wrapping_add((8 * group * kinds) as u32);
                simd::structures(kinds, (8 / size) as u32, |n, k, at| {
                    let d = &mut self.d[first + group + n * step];
                    let at = u64::from(start.wrapping_add(at as u32 * size as u32));
                    let mut b = simd::lane(u128::from(*d), 8 << scale, k).to_le_bytes();
                    if load_it {
                        mem.read(at, &mut b[..size])?;
                        *d = simd::with_lane(u128::from(*d), 8 << scale, k, u64::from_le_bytes(b)) as u64;
                    } else {
                        mem.write(at, &b[..size])?;
                    }
                    Some(())
                })?;
            }
            8 * groups * kinds
        };
        match rm {
            PC => {}
            SP => self.r[rn] = base.wrapping_add(bytes as u32),
            _ => self.r[rn] = base.wrapping_add(self.r[rm]),
        }
        Some(())
    }

    /// A half (`size` 16), single or double register.
    fn number(&self, k: u32, size: u32) -> u64 {
        if size == 64 {
            self.d[k as usize]
        } else {
            self.d[k as usize / 2] >> (k % 2 * 32) & ((1 << size) - 1)
        }
    }

    fn set_number(&mut self, k: u32, size: u32, v: u64) {
        if size == 64 {
            self.d[k as usize] = v;
        } else {
            let (d, low) = (&mut self.d[k as usize / 2], k % 2 * 32);
            *d = *d & !(0xffff_ffff << low) | (v & ((1 << size) - 1)) << low;
        }
    }

    /// Floating point, one number at a time.
    fn float(&mut self, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let size = [0, 16, 32, 64][field(8, 2) as usize];
        // where the odd bit of a register's number goes depends on the size
        let register = |lo: u32, one: u32, size: u32| {
            if size == 64 {
                field(lo, 4) | field(one, 1) << 4
            } else {
                field(lo, 4) << 1 | field(one, 1)
            }
        };
        let (rd, rm) = (register(12, 22, size), register(0, 5, size));
        let (a, b, d) = (self.number(register(16, 7, size), size), self.number(rm, size), self.number(rd, size));
        let mode = Mode::Usual;
        let (neg, other) = (|x| fp::neg(x, size), bit(6));
        let mul = |x, y| fp::mul(x, y, size, mode);
        let add = |x, y| fp::add(x, y, size, mode);
        let r = match (bit(23), field(20, 2)) {
            // vmla, vmls, vnmls, vnmla
            (false, 0) => add(d, if other { neg(mul(a, b)) } else { mul(a, b) }),
            (false, 1) => add(neg(d), if other { neg(mul(a, b)) } else { mul(a, b) }),
            (false, 2) if other => neg(mul(a, b)),
            (false, 2) => mul(a, b),
            (false, _) if other => fp::sub(a, b, size, mode),
            (false, _) => add(a, b),
            (true, 0) if !other => fp::div(a, b, size, mode),
            // vfma, vfms, vfnma, vfnms
            (true, 1) => fp::fused(neg(d), if other { neg(a) } else { a }, b, size, mode),
            (true, 2) => fp::fused(d, if other { neg(a) } else { a }, b, size, mode),
            (true, 3) if !other => {
                if bit(5) || bit(7) {
                    return None;
                }
                fp::constant(field(16, 4) << 4 | field(0, 4), size)
            }
            (true, 3) => match (field(16, 4), bit(7)) {
                (0, false) if size != 16 => b,
                (0, true) => fp::abs(b, size),
                (1, false) => neg(b),
                (1, true) => fp::sqrt(b, size),
                (4, _) => {
                    self.float = fp::flags(d, b, size);
                    return Some(());
                }
                (5, _) if field(0, 4) == 0 && !bit(5) => {
                    self.float = fp::flags(d, 0, size);
                    return Some(());
                }
                (6, true) => fp::round(b, Round::Zero, size, mode),
                (6 | 7, false) => fp::round(b, Round::Even, size, mode),
                // vcvtb, vcvtt
                (2, top) if size != 16 => {
                    let v = self.number(register(0, 5, 32), 32) >> if top { 16 } else { 0 };
                    fp::convert(v & 0xffff, 16, size)
                }
                (3, top) if size != 16 => {
                    let (v, at) = (fp::convert(b, size, 16), if top { 16 } else { 0 });
                    let k = register(12, 22, 32);
                    let old = self.number(k, 32) & !(0xffff << at);
                    self.set_number(k, 32, old | v << at);
                    return Some(());
                }
                // vjcvt
                (9, true) if size == 64 => {
                    let (v, exact) = fp::to_int32(b);
                    self.float = u32::from(exact) << 2;
                    self.set_number(register(12, 22, 32), 32, u64::from(v));
                    return Some(());
                }
                (7, true) if size != 16 => {
                    let v = fp::convert(b, size, 96 - size);
                    self.set_number(register(12, 22, 96 - size), 96 - size, v);
                    return Some(());
                }
                (8, signed) => {
                    let v = self.number(register(0, 5, 32), 32);
                    fp::from_integer(v, 32, !signed, 0, size)
                }
                (k @ (12 | 13), toward_zero) => {
                    let how = if toward_zero { Round::Zero } else { Round::Even };
                    let v = fp::to_integer(b, size, 32, k == 12, 0, how, mode);
                    self.set_number(register(12, 22, 32), 32, v);
                    return Some(());
                }
                (k @ (10 | 11 | 14 | 15), whole) => {
                    // with some bits after the point
                    let from = if whole { 32 } else { 16 };
                    let fraction = from - (field(0, 4) << 1 | field(5, 1)) as i32;
                    let (fraction, unsigned) = (u32::try_from(fraction).ok()?, k & 1 != 0);
                    let long = if size == 16 { self.number(rd, 32) } else { d };
                    if k < 12 {
                        let v = match (whole, unsigned) {
                            (true, _) => long,
                            (_, true) => d & 0xffff,
                            _ => simd::signed(d & 0xffff, 16) as u64,
                        };
                        fp::from_integer(v & 0xffff_ffff, 32, unsigned, fraction, size)
                    } else if whole {
                        let v = fp::to_integer(d, size, 32, unsigned, fraction, Round::Zero, mode);
                        if size == 16 {
                            self.set_number(rd, 32, v);
                            return Some(());
                        }
                        if unsigned || size == 32 {
                            v
                        } else {
                            simd::signed(v, 32) as u64
                        }
                    } else {
                        let v = fp::to_integer(d, size, 64, false, fraction, Round::Zero, mode) as i64;
                        let v = u64::from(limit(v, 16, unsigned));
                        if size == 16 {
                            self.set_number(rd, 32, v);
                            return Some(());
                        }
                        if size == 64 && !unsigned {
                            simd::signed(v, 32) as u64
                        } else {
                            v
                        }
                    }
                }
                _ => return None,
            },
            _ => return None,
        };
        self.set_number(rd, size.max(32), r);
        Some(())
    }

    /// What ARMv8 added, without conditions.
    fn newer(&mut self, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let double = |lo: u32, high: u32| (field(lo, 4) | field(high, 1) << 4) as usize;
        if field(8, 4) == 13 && field(20, 2) == 2 && !bit(23) && (bit(25) || !bit(24)) {
            // products of bytes, added
            let (d, n, m) = (double(12, 22), double(16, 7), double(0, 5));
            let full = bit(6);
            let b = if !bit(25) {
                self.q(m, full)?
            } else if bit(24) {
                return None;
            } else {
                simd::repeat(simd::lane(u128::from(self.d[m & 15]), 32, field(5, 1)), 32)
            };
            let r = simd::dot(self.q(d, full)?, self.q(n, full)?, b, bit(4));
            return self.set_q(d, full, r);
        }
        if field(8, 4) == 8 {
            return self.newer_vector(w);
        }
        if field(24, 2) != 2 || !matches!(field(8, 4), 9..=11) || bit(4) {
            return None;
        }
        if w & 0x00bf_0f50 == 0x00b0_0a40 {
            // vmovx, vins
            let (d, v) = (field(12, 4) << 1 | field(22, 1), self.number(field(0, 4) << 1 | field(5, 1), 32));
            let v = if bit(7) { self.number(d, 16) | v << 16 } else { v >> 16 };
            self.set_number(d, 32, v);
            return Some(());
        }
        let size = [0, 16, 32, 64][field(8, 2) as usize];
        let register = |lo: u32, one: u32, size: u32| {
            if size == 64 {
                field(lo, 4) | field(one, 1) << 4
            } else {
                field(lo, 4) << 1 | field(one, 1)
            }
        };
        let (a, b) = (self.number(register(16, 7, size), size), self.number(register(0, 5, size), size));
        let rd = register(12, 22, size);
        let how = [Round::Away, Round::Even, Round::Up, Round::Down][field(16, 2) as usize];
        let r = match (bit(23), bit(6)) {
            (false, false) => {
                let holds = self.holds([0, 6, 10, 12][field(20, 2) as usize]);
                if holds {
                    a
                } else {
                    b
                }
            }
            (true, less) if field(20, 2) == 0 => fp::pick(a, b, !less, true, size, Mode::Usual),
            (true, true) if field(18, 4) == 14 && !bit(7) => fp::round(b, how, size, Mode::Usual),
            (true, true) if field(18, 4) == 15 => {
                let v = fp::to_integer(b, size, 32, !bit(7), 0, how, Mode::Usual);
                self.set_number(register(12, 22, 32), 32, v);
                return Some(());
            }
            _ => return None,
        };
        self.set_number(rd, size.max(32), r);
        Some(())
    }

    /// Complex numbers, and products of halves.
    fn newer_vector(&mut self, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let double = |lo: u32, high: u32| (field(lo, 4) | field(high, 1) << 4) as usize;
        let single = |lo: u32, high: u32| field(lo, 4) << 1 | field(high, 1);
        let (d, n, m) = (double(12, 22), double(16, 7), double(0, 5));
        let (full, lane, mode) = (bit(6), bit(25), Mode::Simple);
        let old = self.q(d, full)?;
        if bit(4) {
            // vfmal, vfmsl
            let minus = if lane { bit(20) } else { bit(23) };
            if bit(24) || if lane { bit(21) || bit(23) } else { field(20, 2) != 2 } {
                return None;
            }
            let part = |lo, high| u128::from(self.number(single(lo, high), 32));
            let (a, b) = match (full, lane) {
                (true, false) => (u128::from(self.d[n]), u128::from(self.d[m])),
                (false, false) => (part(16, 7), part(0, 5)),
                (true, true) => {
                    let k = field(5, 1) << 1 | field(3, 1);
                    (u128::from(self.d[n]), u128::from(self.d[field(0, 3) as usize]) >> (16 * k))
                }
                (false, true) => {
                    let v = self.number(field(0, 3) << 1 | field(5, 1), 32);
                    (part(16, 7), u128::from(v) >> (16 * field(3, 1)))
                }
            };
            let b = if lane { simd::repeat(simd::lane(b, 16, 0), 16) } else { b };
            return self.set_q(d, full, simd::fused_long(old, a, b, minus, mode));
        }
        let a = self.q(n, full)?;
        let r = if lane {
            // vcmla by one pair
            let (size, b) = if bit(23) {
                (32, simd::repeat(u128::from(self.d[m]) as u64, 64))
            } else {
                (16, simd::repeat(simd::lane(u128::from(self.d[m & 15]), 32, field(5, 1)), 32))
            };
            simd::complex(old, a, b, field(20, 2), size, mode)
        } else {
            let (size, b) = (if bit(20) { 32 } else { 16 }, self.q(m, full)?);
            match (bit(21), bit(23)) {
                (true, _) => simd::complex(old, a, b, field(23, 2), size, mode),
                (false, true) => simd::complex_add(a, b, bit(24), size, mode),
                _ => return None,
            }
        };
        self.set_q(d, full, r)
    }

    /// Between vector registers and memory or general registers.
    fn vector_move(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (rn, rt) = (field(16, 4) as usize, field(12, 4) as usize);
        let double = bit(8);
        if field(8, 4) == 9 {
            // halves
            let k = if field(25, 3) == 6 { field(12, 4) << 1 | field(22, 1) } else { field(16, 4) << 1 | field(7, 1) };
            if field(25, 3) == 6 {
                if !bit(24) || bit(21) || rn == PC && self.thumb && !bit(20) {
                    return None;
                }
                let base = if rn == PC { self.here & !3 } else { self.r[rn] };
                let offset = field(0, 8) * 2;
                let at = if bit(23) { base.wrapping_add(offset) } else { base.wrapping_sub(offset) };
                if bit(20) {
                    self.set_number(k, 32, u64::from(load(mem, at, 2)?));
                } else {
                    mem.write(u64::from(at), &(self.number(k, 16) as u16).to_le_bytes())?;
                }
            } else if !bit(4) {
                return self.float(w);
            } else if field(21, 3) != 0 || field(0, 4) != 0 || field(5, 2) != 0 || rt == PC {
                return None;
            } else if bit(20) {
                self.r[rt] = self.number(k, 16) as u32;
            } else {
                self.set_number(k, 32, u64::from(self.r[rt] & 0xffff));
            }
            return Some(());
        }
        if field(25, 3) == 6 {
            // two general registers
            if field(21, 4) == 2 {
                let m = (field(0, 4) | field(5, 1) << 4) as usize;
                if !double && field(4, 4) & 13 == 1 && rn != PC && rt != PC && !(bit(20) && rn == rt) {
                    let m = field(0, 4) << 1 | field(5, 1);
                    if m == 31 {
                        return None;
                    }
                    for (k, r) in [(m, rt), (m + 1, rn)] {
                        if bit(20) {
                            self.r[r] = self.number(k, 32) as u32;
                        } else {
                            self.set_number(k, 32, u64::from(self.r[r]));
                        }
                    }
                    return Some(());
                }
                if !double || field(4, 4) & 13 != 1 || rn == PC || rt == PC || bit(20) && rn == rt {
                    return None;
                }
                if bit(20) {
                    (self.r[rt], self.r[rn]) = (self.d[m] as u32, (self.d[m] >> 32) as u32);
                } else {
                    self.d[m] = u64::from(self.r[rn]) << 32 | u64::from(self.r[rt]);
                }
                return Some(());
            }
            // single registers are halves of the first sixteen
            let first = if double { 2 * (field(12, 4) | field(22, 1) << 4) } else { field(12, 4) << 1 | field(22, 1) };
            let offset = field(0, 8) * 4;
            let base = if rn == PC { self.here & !3 } else { self.r[rn] };
            let moved = if bit(23) { base.wrapping_add(offset) } else { base.wrapping_sub(offset) };
            let (at, count) = match (bit(24), bit(21)) {
                (true, false) => (moved, if double { 2 } else { 1 }),
                (up, back) if up != bit(23) && !(up && !back) => {
                    if field(0, 8) == 0 || double && bit(0) || rn == PC {
                        return None;
                    }
                    if back {
                        self.r[rn] = moved;
                    }
                    (if bit(23) { base } else { moved }, field(0, 8))
                }
                _ => return None,
            };
            if first + count > 64 || !double && first + count > 32 || count > 32 {
                return None;
            }
            for k in 0..count {
                let at = at.wrapping_add(4 * k);
                let (d, low) = (&mut self.d[(first + k) as usize / 2], (first + k) % 2 * 32);
                if bit(20) {
                    let v = u64::from(load(mem, at, 4)?);
                    *d = *d & !(0xffff_ffff << low) | v << low;
                } else {
                    mem.write(u64::from(at), &((*d >> low) as u32).to_le_bytes())?;
                }
            }
            return Some(());
        }
        if !bit(4) {
            return self.float(w);
        }
        // vmrs, vmsr
        if w & 0x0fff_0fff == 0x0ef1_0a10 {
            if rt == PC {
                let v = self.status() & 0x0fff_ffff | self.float << 28;
                self.set_status(v);
            } else {
                self.r[rt] = self.float << 28;
            }
            return Some(());
        }
        if w & 0x0fff_0fff == 0x0ee1_0a10 && rt != PC {
            // (only the usual rounding)
            let v = self.r[rt];
            self.float = v >> 28;
            return (v & 0x07ff_ff00 == 0).then_some(());
        }
        let n = field(16, 4) << 1 | field(7, 1);
        if field(0, 4) != 0 || rt == PC {
            return None;
        }
        if !double {
            // one single register
            if field(21, 3) != 0 || field(5, 2) != 0 {
                return None;
            }
            let (d, low) = (&mut self.d[n as usize / 2], n % 2 * 32);
            if bit(20) {
                self.r[rt] = (*d >> low) as u32;
            } else {
                *d = *d & !(0xffff_ffff << low) | u64::from(self.r[rt]) << low;
            }
            return Some(());
        }
        let v = (field(16, 4) | field(7, 1) << 4) as usize;
        if bit(23) && !bit(20) {
            // vdup
            let size = match (bit(22), bit(5)) {
                (false, false) => 32,
                (false, true) => 16,
                (true, false) => 8,
                _ => return None,
            };
            if bit(6) {
                return None;
            }
            let x = simd::repeat(u64::from(self.r[rt]), size);
            return self.set_q(v, bit(21), x);
        }
        // one lane
        let code = field(21, 1) << 2 | field(5, 2);
        let (size, k) = match (bit(22), bit(5)) {
            (true, _) => (8, code),
            (false, true) => (16, code >> 1),
            (false, false) if !bit(6) && !bit(23) => (32, code >> 2),
            _ => return None,
        };
        let old = u128::from(self.d[v]);
        if bit(20) {
            let x = simd::lane(old, size, k);
            self.r[rt] = if bit(23) { x as u32 } else { simd::signed(x, size) as u32 };
        } else {
            self.d[v] = simd::with_lane(old, size, k, u64::from(self.r[rt])) as u64;
        }
        Some(())
    }

    /// Integer operations on vectors.  Bit 24 is the variant (`U`).
    fn vector(&mut self, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let n = (field(16, 4) | field(7, 1) << 4) as usize;
        let d = (field(12, 4) | field(22, 1) << 4) as usize;
        let m = (field(0, 4) | field(5, 1) << 4) as usize;
        let (full, u, code) = (bit(6), bit(24), field(20, 2));
        let (size, width) = (8u32 << code, if full { 128 } else { 64 });
        if !bit(23) {
            // three of the same shape
            let what = field(8, 4) << 1 | field(4, 1);
            let (a, b, old) = (self.q(n, full)?, self.q(m, full)?, self.q(d, full)?);
            if what == 24 && full {
                let r = crypto::sha(if u { 4 + code } else { code }, old, a, b)?;
                return if u && code == 3 { None } else { self.set_q(d, true, r) };
            }
            if u && matches!(what, 23 | 25) && matches!(code, 1 | 2) {
                return self.set_q(d, full, simd::add_upper(old, a, b, size, what == 25));
            }
            if what > 23 {
                let pairs = u && matches!((what, bit(21)), (24 | 30, _) | (26, false));
                if full && pairs || what == 24 {
                    return None;
                }
                let r = simd::same_float(
                    what,
                    u,
                    bit(21),
                    if bit(20) { 16 } else { 32 },
                    [a, b, old],
                    width,
                    Mode::Simple,
                )?;
                return self.set_q(d, full, r);
            }
            if code == 3 && !matches!(what, 1 | 3 | 5 | 8..=11 | 16) {
                return None;
            }
            let r = match what {
                8..=11 => simd::same(what, u, code, b, a, old)?,
                20 | 21 if !full => {
                    let (x, y) = simd::pairs(a, b, size, 64);
                    simd::same(what - 8, u, code, x, y, 0)?
                }
                20 | 21 => return None,
                23 if !u && !full => simd::add_pairs(a, b, size, 64),
                _ => simd::same(what, u, code, a, b, old)?,
            };
            return self.set_q(d, full, r);
        }
        if bit(4) {
            let imm = field(7, 1) << 6 | field(16, 6);
            if imm < 8 {
                let v = u32::from(u) << 7 | field(16, 3) << 4 | field(0, 4);
                let old = self.q(d, full)?;
                if field(8, 4) == 15 && bit(5) {
                    return None;
                }
                let r = match simd::constant(field(8, 4), bit(5), v)? {
                    simd::Constant::Move(v) => v,
                    simd::Constant::Or(v) => old | v,
                    simd::Constant::Clear(v) => old & !v,
                };
                return self.set_q(d, full, r);
            }
            // by a constant
            let what = field(8, 4) << 1;
            // (rounded)
            let what = if matches!(what, 16 | 18) && full { what + 1 } else { what };
            if what >= 16 && imm >= 64 || what == 20 && full {
                return None;
            }
            let half = matches!(what, 24 | 26);
            if half || what > 27 {
                let (a, fraction) = (self.q(m, full)?, 64 - imm);
                let size = if half { 16 } else { 32 };
                if imm < 64 - size {
                    return None;
                }
                let r = simd::map(a, size, |x| {
                    if what & 2 == 0 && half || what == 28 {
                        fp::from_integer(x, size, u, fraction, size)
                    } else {
                        fp::to_integer(x, size, size, u, fraction, Round::Zero, Mode::Simple)
                    }
                });
                return self.set_q(d, full, r);
            }
            let (a, old) = match what {
                16..=19 => (self.q(m, true)?, 0),
                20 => (self.q(m, false)?, 0),
                _ => (self.q(m, full)?, self.q(d, full)?),
            };
            return match simd::shift_by(what, u, imm, a, old, false)? {
                simd::Shifted::Whole(v) => self.set_q(d, full || what == 20, v),
                simd::Shifted::Narrow(v) => self.set_q(d, false, u128::from(v)),
            };
        }
        if code != 3 {
            let what = field(8, 4);
            if !full {
                if matches!(what, 4 | 6) {
                    let v = simd::upper_halves(self.q(n, true)?, self.q(m, true)?, size, what == 6, u);
                    return self.set_q(d, false, u128::from(v));
                }
                // halves into a whole
                let a = self.q(n, matches!(what, 1 | 3))?;
                let (b, old) = (self.q(m, false)?, self.q(d, true)?);
                if what == 14 && !u && code == 2 {
                    return self.set_q(d, true, crypto::multiply(self.d[n], self.d[m]));
                }
                let r = simd::long(what, u, code, a, b, old, false)?;
                return self.set_q(d, true, r);
            }
            // by one lane
            if code == 0 {
                return None;
            }
            let (m, k) =
                if code == 1 { (field(0, 3), field(5, 1) << 1 | field(3, 1)) } else { (field(0, 4), field(5, 1)) };
            let b = simd::repeat(simd::lane(u128::from(self.d[m as usize]), size, k), size);
            return match what {
                1 | 5 | 9 if code < 3 => {
                    let (a, old) = (self.q(n, u)?, self.q(d, u)?);
                    let r = simd::same_float(27, what == 9, what == 5, size, [a, b, old], 128, Mode::Simple)?;
                    self.set_q(d, u, r)
                }
                14 | 15 => {
                    let (a, old) = (self.q(n, u)?, self.q(d, u)?);
                    self.set_q(d, u, simd::add_upper(old, a, b, size, what == 15))
                }
                12 | 13 => {
                    let a = self.q(n, u)?;
                    self.set_q(d, u, simd::same(22, what == 13, code, a, b, 0)?)
                }
                3 | 7 | 11 if !u => {
                    let what = [9, 11, 13][what as usize / 4];
                    let r = simd::long(what, false, code, self.q(n, false)?, b, self.q(d, true)?, false)?;
                    self.set_q(d, true, r)
                }
                0 | 4 | 8 => {
                    let (a, old) = (self.q(n, u)?, self.q(d, u)?);
                    let r = if what == 8 {
                        simd::same(19, false, code, a, b, 0)?
                    } else {
                        simd::same(18, what == 4, code, a, b, old)?
                    };
                    self.set_q(d, u, r)
                }
                2 | 6 | 10 => {
                    let what = [0, 8, 0, 10, 0, 12][what as usize / 2];
                    let r = simd::long(what, u, code, self.q(n, false)?, b, self.q(d, true)?, false)?;
                    self.set_q(d, true, r)
                }
                _ => None,
            };
        }
        if !u {
            // vext
            if !full && bit(11) {
                return None;
            }
            let r = simd::extract(self.q(n, full)?, self.q(m, full)?, field(8, 4), width);
            return self.set_q(d, full, r);
        }
        if !bit(11) {
            return self.vector_misc(w, d, m);
        }
        match field(8, 4) {
            // vtbl, vtbx
            8..=11 => {
                let count = field(8, 2) as usize + 1;
                let table: Vec<u8> = self.d.get(n..n + count)?.iter().flat_map(|d| d.to_le_bytes()).collect();
                let other = if full { self.d[d] } else { 0 };
                let r = simd::look_up(&table, u128::from(self.d[m]), u128::from(other));
                self.set_q(d, false, r)
            }
            // vdup
            12 if !bit(7) => {
                let scale = field(16, 4).trailing_zeros();
                if scale > 2 {
                    return None;
                }
                let x = simd::lane(u128::from(self.d[m]), 8 << scale, field(16, 4) >> (scale + 1));
                self.set_q(d, full, simd::repeat(x, 8 << scale))
            }
            _ => None,
        }
    }

    /// Those with one operand.
    fn vector_misc(&mut self, w: u32, d: usize, m: usize) -> Option<()> {
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let full = field(6, 1) != 0;
        let code = field(18, 2);
        let (size, width) = (8u32 << code, if full { 128 } else { 64 });
        let what = field(7, 4);
        if code == 3 {
            return None;
        }
        match (field(16, 2), what) {
            (0, 6 | 7) if code == 0 => {
                let (v, k) = (self.q(m, true)?, (what & 1) << 1 | u32::from(full));
                let old = self.q(d, true)?;
                let r = if k < 2 { crypto::aes_round(old ^ v, k == 1) } else { crypto::aes_mix(v, k == 3) };
                return self.set_q(d, true, r);
            }
            (1, 5) if code == 2 && full => {
                let v = self.q(m, true)?;
                return self.set_q(d, true, crypto::sha1h(v));
            }
            (2, 7) if code == 2 => {
                let (v, old) = (self.q(m, true)?, self.q(d, true)?);
                return self.set_q(d, true, if full { crypto::sha256su0(old, v) } else { crypto::sha1su1(old, v) });
            }
            // vqmovn, vqmovun
            (2, 4 | 5) if full || what == 5 => {
                let unsigned = what == 4 || full;
                let v = simd::narrow_limited(self.q(m, true)?, size, what == 4 || !full, unsigned);
                return self.set_q(d, false, u128::from(v));
            }
            // vmovn
            (2, 4) if !full => {
                let v = simd::narrow(self.q(m, true)?, size);
                return self.set_q(d, false, u128::from(v));
            }
            // vshll by the size
            (2, 6) if !full => {
                let v = simd::widen(self.d[m], size, false);
                return self.set_q(d, true, simd::map(v, 2 * size, |x| x << size));
            }
            // vcvt between halves and singles
            (2, 12) if code == 1 && !full => {
                let v = self.q(m, true)?;
                let r = (0..4).fold(0, |r, k| {
                    let x = fp::plain(simd::lane(v, 32, k), 32);
                    simd::with_lane(r, 16, k, fp::convert(x, 32, 16))
                });
                return self.set_q(d, false, r);
            }
            (2, 14) if code == 1 && !full => {
                let v = u128::from(self.d[m]);
                let r = simd::build(32, |k| fp::convert(fp::plain(simd::lane(v, 16, k), 16), 16, 32));
                return self.set_q(d, true, r);
            }
            // vswp, vtrn, vuzp, vzip
            (2, 0..=3) => {
                let (a, b) = (self.q(d, full)?, self.q(m, full)?);
                if what == 0 && code != 0 || what > 1 && !full && code == 2 {
                    return None;
                }
                if d == m {
                    return None;
                }
                let part = |second| match what {
                    0 => Some(if second { a } else { b }),
                    k => simd::permute([0, 2, 1, 3][k as usize], second, a, b, size, width),
                };
                let (first, second) = (part(false)?, part(true)?);
                self.set_q(d, full, first)?;
                return self.set_q(m, full, second);
            }
            _ => {}
        }
        // sizes there is floating point of
        let real = matches!(code, 1 | 2);
        let a = self.q(m, full)?;
        let r = match (field(16, 2), what) {
            (0, 0) => simd::reverse(a, size, 64),
            (0, 1) if code < 2 => simd::reverse(a, size, 32),
            (0, 2) if code == 0 => simd::reverse(a, 8, 16),
            (0, 4 | 5) => simd::add_pairs_long(a, size, what == 5),
            (0, 12 | 13) => {
                let sums = simd::add_pairs_long(a, size, what == 13);
                simd::same(16, false, code + 1, sums, self.q(d, full)?, 0)?
            }
            (0, 8) => simd::leading_signs(a, size),
            (0, 9) => simd::leading_zeros(a, size),
            (0, 14 | 15) => simd::map(a, size, |x| {
                let x = i128::from(simd::signed(x, size));
                simd::clamp(if what == 15 { -x } else { x.abs() }, size, false)
            }),
            (1, 14) if real => simd::map(a, size, |x| fp::abs(x, size)),
            (1, 15) if real => simd::map(a, size, |x| fp::neg(x, size)),
            (1, 8..=12) if real => simd::map(a, size, |x| {
                let order = fp::compare(x, 0, size, Mode::Simple);
                let holds = order.is_some_and(|o| match what {
                    8 => o.is_gt(),
                    9 => o.is_ge(),
                    10 => o.is_eq(),
                    11 => o.is_le(),
                    _ => o.is_lt(),
                });
                u64::from(holds) * (u64::MAX >> (64 - size))
            }),
            (2, 8..=11 | 13 | 15) if real => {
                let how = match what {
                    8 | 9 => Round::Even,
                    10 => Round::Away,
                    11 => Round::Zero,
                    13 => Round::Down,
                    _ => Round::Up,
                };
                simd::map(a, size, |x| fp::round(x, how, size, Mode::Simple))
            }
            (3, 0..=7) if real => {
                let how = [Round::Away, Round::Even, Round::Up, Round::Down][what as usize / 2];
                simd::map(a, size, |x| fp::to_integer(x, size, size, what & 1 != 0, 0, how, Mode::Simple))
            }
            (3, 8 | 9) if code == 2 => simd::map(a, size, |x| fp::guess_fraction(x, what == 9)),
            (3, 10 | 11) if real => simd::map(a, size, |x| fp::guess(x, what == 11, size, Mode::Simple)),
            (3, 12 | 13) if real => simd::map(a, size, |x| fp::from_integer(x, size, what == 13, 0, size)),
            (3, 14 | 15) if real => {
                simd::map(a, size, |x| fp::to_integer(x, size, size, what == 15, 0, Round::Zero, Mode::Simple))
            }
            (0, 10) if code == 0 => simd::count_ones(a),
            (0, 11) if code == 0 => !a,
            (1, 0) => simd::same(6, false, code, a, 0, 0)?,
            (1, 1) => simd::same(7, false, code, a, 0, 0)?,
            (1, 2) => simd::same(17, true, code, a, 0, 0)?,
            (1, 3) => simd::same(7, false, code, 0, a, 0)?,
            (1, 4) => simd::same(6, false, code, 0, a, 0)?,
            (1, 6) => simd::map(a, size, |x| simd::signed(x, size).unsigned_abs()),
            (1, 7) => simd::map(a, size, u64::wrapping_neg),
            _ => return None,
        };
        self.set_q(d, full, r)
    }
}

/// `crc32`, `crc32c`: `old` with the lowest `bits` bits of `v`.
fn checksum(old: u32, v: u32, bits: u32, other: bool) -> u32 {
    let poly = if other { 0x82f6_3b78 } else { 0xedb8_8320 };
    (0..bits).fold(old, |r, k| (r >> 1) ^ (((r ^ v >> k) & 1) * poly))
}

/// `rev`, `rev16`, `revsh`
fn reverse(v: u32, kind: u32) -> Option<u32> {
    match kind {
        0 => Some(v.swap_bytes()),
        1 => Some(v.swap_bytes().rotate_left(16)),
        3 => Some(sext(v.swap_bytes() >> 16, 16)),
        _ => None,
    }
}

/// `sxth`, `uxth`, `sxtb16`, `uxtb16`, `sxtb`, `uxtb`.  (Those on two halves
/// also add by halves, and are not done here.)
fn extend(v: u32, kind: u32) -> Option<u32> {
    match kind {
        0 => Some(sext(v & 0xffff, 16)),
        1 => Some(v & 0xffff),
        4 => Some(sext(v & 0xff, 8)),
        5 => Some(v & 0xff),
        _ => None,
    }
}

fn half(v: u32, top: u32) -> i64 {
    i64::from((v >> (16 * top)) as u16 as i16)
}

/// The products of both halves (`x`: crossed), added or subtracted.
fn twice(a: u32, b: u32, x: bool, subtract: bool) -> i64 {
    let b = if x { b.rotate_right(16) } else { b };
    let (low, high) = (half(a, 0) * half(b, 0), half(a, 1) * half(b, 1));
    if subtract {
        low - high
    } else {
        low + high
    }
}

/// `usad8`
fn distance(a: u32, b: u32) -> u32 {
    a.to_le_bytes().iter().zip(b.to_le_bytes()).map(|(x, y)| u32::from(x.abs_diff(y))).sum()
}

/// `v` in `size` bits, or what comes closest.
fn limit(v: i64, size: u32, unsigned: bool) -> u32 {
    simd::clamp(i128::from(v), size, unsigned) as u32
}

fn halves(v: u32, f: impl Fn(u32) -> u32) -> u32 {
    f(v >> 16) << 16 | f(v & 0xffff) & 0xffff
}

/// `qadd` and its kin: `b` may be doubled first.
fn add_limited(a: u32, b: u32, double: bool, subtract: bool) -> u32 {
    let b = i64::from(b as i32);
    let b = if double { i64::from(limit(2 * b, 32, false) as i32) } else { b };
    let a = i64::from(a as i32);
    limit(if subtract { a - b } else { a + b }, 32, false)
}

/// `pkhbt`, `pkhtb`
fn join(a: u32, b: u32, top: bool) -> u32 {
    if top {
        a & 0xffff_0000 | b & 0xffff
    } else {
        a & 0xffff | b & 0xffff_0000
    }
}

/// `sxtab16`, `uxtab16`
fn extend_both(v: u32, a: u32, signed: bool) -> u32 {
    let one = |v: u32| if signed { sext(v & 0xff, 8) } else { v & 0xff };
    let (low, high) = (one(v).wrapping_add(a), one(v >> 16).wrapping_add(a >> 16));
    low & 0xffff | high << 16
}

/// The upper half of a signed product, added to or subtracted from `more`.
fn upper(a: u32, b: u32, more: u32, round: bool, subtract: bool) -> u32 {
    let p = i64::from(a as i32) * i64::from(b as i32);
    let more = i64::from(more as i32) << 32;
    let v = if subtract { more.wrapping_sub(p) } else { more.wrapping_add(p) };
    (v.wrapping_add(if round { 1 << 31 } else { 0 }) >> 32) as u32
}

fn divide(a: u32, b: u32, signed: bool) -> u32 {
    match (b, signed) {
        (0, _) => 0,
        (_, true) => (a as i32).wrapping_div(b as i32) as u32,
        _ => a / b,
    }
}

/// `ubfx`, `sbfx`
fn bits(v: u32, lsb: u32, width: u32, signed: bool) -> Option<u32> {
    if lsb + width > 32 {
        return None;
    }
    let v = v << (32 - lsb - width);
    Some(if signed { ((v as i32) >> (32 - width)) as u32 } else { v >> (32 - width) })
}

/// `bfi`, `bfc`
fn insert(old: u32, v: u32, lsb: u32, msb: u32) -> Option<u32> {
    if msb < lsb {
        return None;
    }
    let mask = (u32::MAX >> (31 - (msb - lsb))) << lsb;
    Some(old & !mask | v << lsb & mask)
}

fn load(mem: &impl Memory, at: u32, size: usize) -> Option<u32> {
    let mut b = [0; 4];
    mem.read(u64::from(at), &mut b[..size])?;
    Some(u32::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Code(Vec<u8>, Vec<u8>);

    impl Memory for Code {
        fn read(&self, addr: u64, buf: &mut [u8]) -> Option<()> {
            let (d, a) = if addr < 0x1000 { (&self.0, addr) } else { (&self.1, addr - 0x1000) };
            buf.copy_from_slice(d.get(a as usize..a as usize + buf.len())?);
            Some(())
        }
        fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
            let a = addr.checked_sub(0x1000)? as usize;
            self.1.get_mut(a..a + data.len())?.copy_from_slice(data);
            Some(())
        }
    }

    /// Run Thumb code with `r1`, `r2` and (as `d1`, `d2`) two vectors.
    fn run(code: &[u16], r: [u32; 2], d: [u64; 2]) -> (Cpu, Code) {
        let bytes = code.iter().chain([&0x4770]).flat_map(|w| w.to_le_bytes()).collect();
        let mut mem = Code(bytes, (0..=255).collect());
        let mut cpu = Cpu::new();
        (cpu.r[1], cpu.r[2], cpu.r[13]) = (r[0], r[1], 0x1080);
        (cpu.d[1], cpu.d[2]) = (d[0], d[1]);
        cpu.run(&mut mem, 1, 0xffff_0000, 1000).unwrap();
        (cpu, mem)
    }

    #[test]
    fn instructions() {
        let r0 = |code: &[u16], a, b| run(code, [a, b], [0; 2]).0.r[0];
        assert_eq!(r0(&[0xfb51, 0xf002], 0x4000_0000, 12), 3); // smmul r0, r1, r2
        assert_eq!(r0(&[0xba08], 0x1234_5678, 0), 0x7856_3412); // rev r0, r1
        assert_eq!(r0(&[0x2000, 0xf361, 0x200f], 0x1ff, 0), 0xff00); // movs r0, #0; bfi r0, r1, #8, #8
                                                                     // cmp r1, r2; ite eq; moveq r0, #1; movne r0, #2
        assert_eq!(r0(&[0x4291, 0xbf0c, 0x2001, 0x2002], 5, 5), 1);
        assert_eq!(r0(&[0x4291, 0xbf0c, 0x2001, 0x2002], 5, 6), 2);
        assert_eq!(r0(&[0xb406, 0xbc05], 7, 8), 7); // push {r1, r2}; pop {r0, r2}
        let (cpu, _) = run(&[0xfba1, 0x0302], [0xffff_ffff, 16], [0; 2]); // umull r0, r3, r1, r2
        assert_eq!((cpu.r[0], cpu.r[3]), (0xffff_fff0, 15));
    }

    #[test]
    fn vectors() {
        let (a, b) = (0x0102_0304_0506_0708, 0xff00_ff00_1111_2222);
        assert_eq!(run(&[0xff01, 0x0112], [0; 2], [a, b]).0.d[0], a ^ b); // veor d0, d1, d2
        let cpu = run(&[0xffb2, 0x1182], [0; 2], [a, b]).0; // vzip.8 d1, d2
        assert_eq!((cpu.d[1], cpu.d[2]), (0x1105_1106_2207_2208, 0xff01_0002_ff03_0004));
        // vld2.8 {d0, d1}, [r1]
        let cpu = run(&[0xf921, 0x080f], [0x1000, 0], [a, b]).0;
        assert_eq!((cpu.d[0], cpu.d[1]), (0x0e0c_0a08_0604_0200, 0x0f0d_0b09_0705_0301));
        // vldr d0, [r1, #8]; vmov r0, r1, d0
        let cpu = run(&[0xed91, 0x0b02, 0xec51, 0x0b10], [0x1000, 0], [a, b]).0;
        assert_eq!((cpu.r[0], cpu.r[1]), (0x0b0a_0908, 0x0f0e_0d0c));
    }

    /// Run A32 code with `r0`, `r1` and (as `d1`, `d2`) two numbers.
    fn arm(code: &[u32], r: [u32; 2], d: [f64; 2]) -> u32 {
        let bytes = code.iter().chain([&0xe12f_ff1e]).flat_map(|w| w.to_le_bytes()).collect();
        let mut mem = Code(bytes, vec![0; 256]);
        let mut cpu = Cpu::new();
        (cpu.r[0], cpu.r[1], cpu.r[13]) = (r[0], r[1], 0x1080);
        (cpu.d[1], cpu.d[2]) = (d[0].to_bits(), d[1].to_bits());
        cpu.run(&mut mem, 0, 0xffff_0000, 1000).unwrap();
        cpu.r[0]
    }

    #[test]
    fn floating_point() {
        let r0 = |code: &[u32], a, b| arm(code, [1, 0], [a, b]);
        // vadd.f64 d0, d1, d2; vcvt.s32.f64 s0, d0; vmov r0, s0
        assert_eq!(r0(&[0xee31_0b02, 0xeebd_0bc0, 0xee10_0a10], 1.25, -3.5), -2i32 as u32);
        // vadd.f64 d0, d1, d2; vcmp.f64 d0, d1; vmrs APSR_nzcv, fpscr; movne r0, #7
        let code = [0xee31_0b02, 0xeeb4_0b41, 0xeef1_fa10, 0x13a0_0007];
        assert_eq!(r0(&code, 1.0, 0.0), 1);
        assert_eq!(r0(&code, 1.0, 2.0), 7);
        assert_eq!(r0(&code, f64::NAN, 2.0), 7);
    }

    #[test]
    fn later_additions() {
        // vmaxnm.f64 d0, d1, d2; vcvta.s32.f64 s0, d0; vmov r0, s0; bx lr
        assert_eq!(arm(&[0xfe81_0b02, 0xfebc_0bc0, 0xee10_0a10, 0xe12f_ff1e], [0; 2], [2.5, -7.0]), 3);
        // cmp r0, r1; vselgt.f64 d0, d1, d2; vcvt.s32.f64 s0, d0; vmov r0, s0; bx lr
        let choose = [0xe150_0001, 0xfe31_0b02, 0xeebd_0bc0, 0xee10_0a10, 0xe12f_ff1e];
        assert_eq!(arm(&choose, [5, 4], [10.0, 20.0]), 10);
        assert_eq!(arm(&choose, [4, 5], [10.0, 20.0]), 20);
    }

    #[test]
    fn halves() {
        // vmov.f16 s0, r0; vmov.f16 s1, r1; ..
        let run = |code: &[u32], a, b| arm(&[&[0xee00_0910, 0xee00_1990], code].concat(), [a, b], [0.0; 2]);
        assert_eq!(run(&[0xee30_0920, 0xee10_0910], 0x3c00, 0x4100), 0x4300); // vadd.f16; vmov.f16 r0, s0
        assert_eq!(run(&[0xee30_0920, 0xeebd_09c0, 0xee10_0a10], 0x3c00, 0xc500), -4i32 as u32); // .. vcvt.s32.f16
        assert_eq!(run(&[0xeeba_09ce, 0xee10_0a10], 40, 0), 0x4100); // vcvt.f16.s32 s0, s0, #4
        assert_eq!(run(&[0xfeb0_0ae0, 0xee10_0a10], 0x1234, 0x5678), 0x5678_1234); // vins.f16 s0, s1
        assert_eq!(run(&[0xeeb2_0a40, 0xee10_0a10], 0x4100, 0), 2.5f32.to_bits()); // vcvtb.f32.f16 s0, s0
        assert_eq!(run(&[0xf3b6_0700, 0xee10_0a10], 0x4100, 0), 2.5f32.to_bits()); // vcvt.f32.f16 q0, d0
        assert_eq!(run(&[0xf210_0c11, 0xee10_0a10], 0x4100, 0x3c00), 0x4100); // vfma.f16 d0, d0, d1
    }

    #[test]
    fn exclusive_and_parts() {
        let r0 = |code: &[u32], a, b| arm(code, [a, b], [0.0; 2]);
        // strex r3, r1, [r0]; mov r0, r3
        assert_eq!(r0(&[0xe180_3f91, 0xe1a0_0003], 0x1000, 7), 1);
        // ldrex r2, [r0]; strex r3, r1, [r0]; ldr r4, [r0]; add r0, r3, r4
        assert_eq!(r0(&[0xe190_2f9f, 0xe180_3f91, 0xe590_4000, 0xe083_0004], 0x1000, 7), 7);
        assert_eq!(r0(&[0xe6a7_0011], 0, 300), 127); // ssat r0, #8, r1
        assert_eq!(r0(&[0xe101_0050], 0x7fff_ffff, 5), 0x7fff_ffff); // qadd r0, r0, r1
        assert_eq!(r0(&[0xe6c0_0071], 0x0001_0002, 0x1122_3344), 0x0023_0046); // uxtab16 r0, r0, r1
                                                                               // uadd8 r2, r0, r1; sel r0, r0, r1
        assert_eq!(r0(&[0xe650_2f91, 0xe680_0fb1], 0xff01_ff01, 0x0202_0202), 0xff02_ff02);
    }

    #[test]
    fn checksums() {
        let bytes = |c: u32| b"123456789".iter().fold(!0, |r, &b| arm(&[c], [r, u32::from(b)], [0.0; 2]));
        assert_eq!(!bytes(0xe100_0041), 0xcbf4_3926); // crc32b r0, r0, r1
        assert_eq!(!bytes(0xe100_0241), 0xe306_9283); // crc32cb r0, r0, r1
        let text = [u32::from_le_bytes(*b"1234"), u32::from_le_bytes(*b"5678")];
        // crc32w r0, r1, r2 of Thumb, then crc32b r0, r0, r1 of ARM
        let word = |r, v| run(&[0xfac1, 0xf0a2], [r, v], [0; 2]).0.r[0];
        let r = word(word(!0, text[0]), text[1]);
        assert_eq!(!arm(&[0xe100_0041], [r, u32::from(b'9')], [0.0; 2]), 0xcbf4_3926);
    }

    #[test]
    fn without_privileges() {
        // strt r1, [r0], #4; sub r3, r0, #4; ldrbt r2, [r3], #1; add r0, r0, r2
        let code = [0xe4a0_1004, 0xe240_3004, 0xe4f3_2001, 0xe080_0002];
        assert_eq!(arm(&code, [0x1000, 0x1234_5678], [0.0; 2]), 0x1004 + 0x78);
        assert_eq!(arm(&[0xf590_f000, 0xf5d1_f000, 0xf4d0_f000], [5, 0], [0.0; 2]), 5);
        // pldw, pld, pli
    }

    #[test]
    fn stays_in_its_memory() {
        let code = [0x6800u16, 0xe7fe]; // ldr r0, [r0]; b .
        let mut mem = Code(code.iter().flat_map(|w| w.to_le_bytes()).collect(), vec![0; 16]);
        let mut cpu = Cpu::new();
        cpu.r[0] = 0x8000_0000;
        assert!(cpu.run(&mut mem, 1, 0xffff_0000, 100).is_none());
        assert!(cpu.run(&mut mem, 3, 0xffff_0000, 100).is_none());
    }
}
