//! A small ARM64 interpreter: the instructions a Frida gadget is made of, to
//! run one function of it without the library being loaded or started.

use super::fp::{self, Mode, Round};
use super::{crypto, simd, Memory};

pub(super) struct Cpu {
    /// x0 to x30, and sp.
    pub x: [u64; 32],
    pub pc: u64,
    /// The vector registers.
    q: [u128; 32],
    /// The address of the last exclusive load.
    exclusive: Option<u64>,
    n: bool,
    z: bool,
    c: bool,
    v: bool,
}

const SP: usize = 31;

fn sext(v: u64, bits: u32) -> u64 {
    (((v << (64 - bits)) as i64) >> (64 - bits)) as u64
}

fn ror(v: u64, n: u32, bits: u32) -> u64 {
    if bits == 64 {
        v.rotate_right(n)
    } else {
        u64::from((v as u32).rotate_right(n))
    }
}

/// The value of a logical (bit mask) immediate, and the masks of a bit field
/// move (`DecodeBitMasks` of the architecture manual).
fn bit_masks(n: u32, imms: u32, immr: u32, immediate: bool) -> Option<(u64, u64)> {
    let len = (n << 6 | !imms & 0x3f).checked_ilog2()?;
    if len == 0 {
        return None;
    }
    let esize = 1u32 << len;
    let levels = esize - 1;
    let (s, r) = (imms & levels, immr & levels);
    if immediate && s == levels {
        return None;
    }
    let ones = |k: u32| if k >= 64 { u64::MAX } else { (1u64 << k) - 1 };
    let replicate = |v: u64| (0..64 / esize).fold(0, |a, k| a | v << (k * esize));
    let welem = ones(s + 1);
    let telem = ones((s.wrapping_sub(r) & levels) + 1);
    let turned = if r == 0 { welem } else { (welem >> r | welem << (esize - r)) & ones(esize) };
    Some((replicate(turned), replicate(telem)))
}

impl Cpu {
    pub fn new() -> Cpu {
        Cpu { x: [0; 32], pc: 0, q: [0; 32], exclusive: None, n: false, z: false, c: false, v: false }
    }

    /// Register `r`, where 31 reads as zero.
    fn r(&self, r: usize, wide: bool) -> u64 {
        let v = if r == 31 { 0 } else { self.x[r] };
        if wide {
            v
        } else {
            v & 0xffff_ffff
        }
    }

    fn set(&mut self, r: usize, v: u64, wide: bool) {
        if r != 31 {
            self.x[r] = if wide { v } else { v & 0xffff_ffff };
        }
    }

    fn add(&mut self, a: u64, b: u64, carry: bool, wide: bool, flags: bool) -> u64 {
        let bits = if wide { 64 } else { 32 };
        let mask = u64::MAX >> (64 - bits);
        let (a, b) = (a & mask, b & mask);
        let sum = u128::from(a) + u128::from(b) + u128::from(carry);
        let r = sum as u64 & mask;
        if flags {
            let top = bits - 1;
            self.n = r >> top & 1 != 0;
            self.z = r == 0;
            self.c = sum >> bits != 0;
            self.v = (a ^ r) & (b ^ r) & (1 << top) != 0;
        }
        r
    }

    fn flags(&mut self, v: u32) {
        (self.n, self.z, self.c, self.v) = (v & 8 != 0, v & 4 != 0, v & 2 != 0, v & 1 != 0);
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

    /// Run until a return to `stop`.  `None`: an instruction or an address
    /// out of reach, or more than `limit` instructions.
    pub fn run(&mut self, mem: &mut impl Memory, entry: u64, stop: u64, limit: usize) -> Option<()> {
        self.pc = entry;
        self.x[30] = stop;
        for _ in 0..limit {
            if self.pc == stop {
                return Some(());
            }
            let args = std::array::from_fn(|k| self.x[k]);
            if let Some(v) = mem.import(self.pc, args) {
                self.x[0] = v;
                self.pc = self.x[30];
                continue;
            }
            let w = load_n(mem, self.pc, 4)? as u32;
            self.step(mem, w)?;
        }
        None
    }

    pub fn step(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (rd, rn, rm) = (field(0, 5) as usize, field(5, 5) as usize, field(16, 5) as usize);
        let wide = bit(31);
        let bits = if wide { 64 } else { 32 };
        let next = self.pc.wrapping_add(4);
        let jump = |pc: u64, v: u32, len: u32| pc.wrapping_add(sext(u64::from(v), len) << 2);
        // branches
        if w & 0x7c00_0000 == 0x1400_0000 {
            let to = jump(self.pc, field(0, 26), 26);
            if bit(31) {
                if let Some(v) = mem.call([self.x[0], self.x[1], self.x[2]]) {
                    self.x[0] = v;
                    self.pc = next;
                    return Some(());
                }
                self.x[30] = next;
            }
            self.pc = to;
            return Some(());
        }
        if w & 0xff00_0010 == 0x5400_0000 {
            self.pc = if self.holds(field(0, 4)) { jump(self.pc, field(5, 19), 19) } else { next };
            return Some(());
        }
        if w & 0x7e00_0000 == 0x3400_0000 {
            let taken = (self.r(rd, wide) == 0) != bit(24);
            self.pc = if taken { jump(self.pc, field(5, 19), 19) } else { next };
            return Some(());
        }
        if w & 0x7e00_0000 == 0x3600_0000 {
            let k = field(19, 5) | u32::from(wide) << 5;
            let taken = (self.r(rd, true) >> k & 1 != 0) == bit(24);
            self.pc = if taken { jump(self.pc, field(5, 14), 14) } else { next };
            return Some(());
        }
        if w & 0xff9f_fc1f == 0xd61f_0000 && field(21, 2) != 3 {
            let to = self.r(rn, true);
            if field(21, 2) == 1 {
                self.x[30] = next;
            }
            self.pc = to;
            return Some(());
        }
        // the same with authentication: here pointers are never signed
        if w & 0xfe9f_f800 == 0xd61f_0800 && field(21, 2) != 3 && (bit(24) || rd == 31) {
            let to = match field(21, 2) {
                2 if bit(24) || rn != 31 => return None,
                2 => self.x[30],
                _ => self.r(rn, true),
            };
            if field(21, 2) == 1 {
                self.x[30] = next;
            }
            self.pc = to;
            return Some(());
        }
        self.pc = next;
        // cfinv, xaflag, axflag
        match w {
            0xd500_401f => self.c = !self.c,
            0xd500_403f => {
                let (z, c) = (self.z, self.c);
                (self.n, self.z, self.c, self.v) = (!c && !z, z && c, c || z, !c && z);
            }
            0xd500_405f => (self.n, self.z, self.c, self.v) = (false, self.z || self.v, self.c && !self.v, false),
            _ => {}
        }
        if matches!(w, 0xd500_401f | 0xd500_403f | 0xd500_405f) {
            return Some(());
        }
        // hint instructions (nop, pointer authentication, landing pads)
        if w & 0xffff_f01f == 0xd503_201f {
            return Some(());
        }
        // mrs tpidr_el0: the thread's own memory
        if w & 0xffff_ffe0 == 0xd53b_d040 {
            self.set(rd, mem.thread(), true);
            return Some(());
        }
        // barriers, clrex
        if w & 0xffff_f01f == 0xd503_301f && matches!(field(5, 3), 2 | 4..=7) {
            if field(5, 3) == 2 {
                self.exclusive = None;
            }
            return Some(());
        }
        // nzcv; and fpcr, fpsr, which stay as they are
        match w >> 5 {
            0x6a9_da10 => {
                let v = [self.n, self.z, self.c, self.v].iter().fold(0, |r, f| r << 1 | u64::from(*f));
                self.set(rd, v << 28, true);
                return Some(());
            }
            0x6a8_da10 => {
                self.flags((self.r(rd, true) >> 28) as u32);
                return Some(());
            }
            // ctr_el0: how caches are cleaned; dc, ic: there are none
            0x6a9_d801 => {
                self.set(rd, 0x8444_c004, true);
                return Some(());
            }
            0x6a8_5bd9 | 0x6a8_5bd1 | 0x6a8_5bf1 | 0x6a8_5ba9 => return Some(()),
            0x6a9_da20 | 0x6a9_da21 => {
                self.set(rd, 0, true);
                return Some(());
            }
            0x6a8_da20 | 0x6a8_da21 => return (self.r(rd, true) == 0).then_some(()),
            _ => {}
        }
        match w >> 23 & 0x3f {
            // adr, adrp
            0x20 | 0x21 => {
                let imm = sext(u64::from(field(5, 19) << 2 | field(29, 2)), 21);
                let pc = next - 4;
                let v = if wide { (pc & !0xfff).wrapping_add(imm << 12) } else { pc.wrapping_add(imm) };
                self.set(rd, v, true);
                return Some(());
            }
            // add, sub (immediate)
            0x22 => {
                let imm = u64::from(field(10, 12)) << if bit(22) { 12 } else { 0 };
                let (b, carry) = if bit(30) { (!imm, true) } else { (imm, false) };
                let v = self.add(self.x[rn], b, carry, wide, bit(29));
                if rd == SP && !bit(29) {
                    self.x[SP] = v;
                } else {
                    self.set(rd, v, wide);
                }
                return Some(());
            }
            // logical (immediate)
            0x24 if wide || !bit(22) => {
                let (imm, _) = bit_masks(field(22, 1), field(10, 6), field(16, 6), true)?;
                let v = self.logical(field(29, 2), self.r(rn, wide), imm, wide);
                if rd == SP && field(29, 2) != 3 {
                    self.x[SP] = v;
                } else {
                    self.set(rd, v, wide);
                }
                return Some(());
            }
            // movn, movz, movk
            0x25 if wide || !bit(22) => {
                let shift = field(21, 2) * 16;
                let imm = u64::from(field(5, 16)) << shift;
                let v = match field(29, 2) {
                    0 => !imm,
                    2 => imm,
                    3 => self.r(rd, true) & !(0xffff << shift) | imm,
                    _ => return None,
                };
                self.set(rd, v, wide);
                return Some(());
            }
            // sbfm, bfm, ubfm
            0x26 if bit(22) == wide && (wide || !bit(21) && !bit(15)) => {
                let (immr, imms) = (field(16, 6), field(10, 6));
                let (wmask, tmask) = bit_masks(field(22, 1), imms, immr, false)?;
                let src = self.r(rn, wide);
                let old = self.r(rd, wide);
                let turned = ror(src, immr, bits);
                let v = match field(29, 2) {
                    0 => {
                        let top = if src >> imms & 1 != 0 { u64::MAX } else { 0 };
                        top & !tmask | turned & wmask & tmask
                    }
                    1 => old & !(wmask & tmask) | turned & wmask & tmask,
                    2 => turned & wmask & tmask,
                    _ => return None,
                };
                self.set(rd, v, wide);
                return Some(());
            }
            // extr
            0x27 if bit(22) == wide && field(29, 2) == 0 && !bit(21) => {
                let k = field(10, 6);
                if k >= bits {
                    return None;
                }
                let (hi, lo) = (self.r(rn, wide), self.r(rm, wide));
                let v = if k == 0 { lo } else { lo >> k | hi << (bits - k) };
                self.set(rd, v, wide);
                return Some(());
            }
            0x20..=0x27 => return None,
            _ => {}
        }
        // load and store
        if w & 0x0a00_0000 == 0x0800_0000 {
            return self.load_store(mem, w);
        }
        if w >> 25 & 7 == 7 {
            if w >> 28 & 5 == 1 {
                return if bit(29) { None } else { self.float(w) };
            }
            return self.vector(w);
        }
        // the operand of the register forms, shifted
        let shifted = |cpu: &Cpu| {
            let (v, k) = (cpu.r(rm, wide), field(10, 6) % bits);
            match field(22, 2) {
                0 => v << k,
                1 => v >> k,
                2 => (sext(v, bits) as i64 >> k) as u64,
                _ => ror(v, k, bits),
            }
        };
        match w >> 24 & 0x1f {
            // logical (register)
            0x0a if wide || !bit(15) => {
                let b = shifted(self);
                let b = if bit(21) { !b } else { b };
                let v = self.logical(field(29, 2), self.r(rn, wide), b, wide);
                self.set(rd, v, wide);
            }
            // add, sub (register)
            0x0b if if bit(21) {
                field(22, 2) == 0 && field(10, 3) <= 4
            } else {
                field(22, 2) != 3 && (wide || !bit(15))
            } =>
            {
                let (a, b) = if bit(21) {
                    let v = self.r(rm, true);
                    let kind = field(13, 3);
                    let len = 8 << (kind & 3);
                    let v = if kind & 4 != 0 { sext(v, len) } else { v & u64::MAX >> (64 - len) };
                    (self.x[rn], v << field(10, 3))
                } else {
                    (self.r(rn, wide), shifted(self))
                };
                let (b, carry) = if bit(30) { (!b, true) } else { (b, false) };
                let v = self.add(a, b, carry, wide, bit(29));
                if rd == SP && bit(21) && !bit(29) {
                    self.x[SP] = v;
                } else {
                    self.set(rd, v, wide);
                }
            }
            0x1a => {
                let (a, b) = (self.r(rn, wide), self.r(rm, wide));
                let v = match field(21, 3) {
                    // adc, sbc
                    0 if field(10, 6) == 0 => {
                        let b = if bit(30) { !b } else { b };
                        self.add(a, b, self.c, wide, bit(29))
                    }
                    // rmif, setf8, setf16
                    0 if field(29, 3) == 5 && field(10, 5) == 1 && !bit(4) => {
                        let v = ror(a, field(15, 6), 64) as u32;
                        let old = [self.n, self.z, self.c, self.v].iter().fold(0, |r, f| r << 1 | u32::from(*f));
                        self.flags(old & !field(0, 4) | v & field(0, 4));
                        return Some(());
                    }
                    0 if field(29, 3) == 1 && w & 0x1f_bc1f == 0x080d => {
                        let top = if bit(14) { 15 } else { 7 };
                        self.n = a >> top & 1 != 0;
                        self.z = a & ((2 << top) - 1) == 0;
                        self.v = (a >> top ^ a >> (top + 1)) & 1 != 0;
                        return Some(());
                    }
                    // csel, csinc, csinv, csneg
                    4 if !bit(29) && !bit(11) => match (self.holds(field(12, 4)), bit(30), field(10, 2)) {
                        (true, ..) => a,
                        (_, false, 0) => b,
                        (_, false, 1) => b.wrapping_add(1),
                        (_, true, 0) => !b,
                        (_, true, 1) => b.wrapping_neg(),
                        _ => return None,
                    },
                    // ccmn, ccmp
                    2 if bit(29) && !bit(10) && !bit(4) => {
                        if self.holds(field(12, 4)) {
                            let b = if bit(11) { rm as u64 } else { b };
                            let (b, carry) = if bit(30) { (!b, true) } else { (b, false) };
                            self.add(a, b, carry, wide, true);
                        } else {
                            (self.n, self.z, self.c, self.v) = (bit(3), bit(2), bit(1), bit(0));
                        }
                        return Some(());
                    }
                    6 if bit(30) && !bit(29) && rm == 0 => match field(10, 6) {
                        0 => a.reverse_bits() >> (64 - bits),
                        1 => u64::from((a as u32).swap_bytes().rotate_left(16)) | rev16_high(a, wide),
                        2 if !wide => u64::from((a as u32).swap_bytes()),
                        2 => u64::from((a as u32).swap_bytes()) | u64::from(((a >> 32) as u32).swap_bytes()) << 32,
                        3 if wide => a.swap_bytes(),
                        4 => u64::from((a << (64 - bits)).leading_zeros().min(bits)),
                        _ => return None,
                    },
                    // pointer authentication
                    6 if field(29, 3) == 6 && rm == 1 && field(10, 6) < 18 => return Some(()),
                    6 if !bit(30) && !bit(29) => {
                        let k = (b % u64::from(bits)) as u32;
                        match field(10, 6) {
                            2 => a.checked_div(b).unwrap_or(0),
                            3 if b == 0 => 0,
                            3 => (sext(a, bits) as i64).wrapping_div(sext(b, bits) as i64) as u64,
                            8 => a << k,
                            9 => a >> k,
                            10 => (sext(a, bits) as i64 >> k) as u64,
                            11 => ror(a, k, bits),
                            // crc32, crc32c
                            what @ 16..=23 if wide == (what & 3 == 3) => {
                                let poly = if what & 4 != 0 { 0x82f6_3b78 } else { 0xedb8_8320 };
                                (0..8 << (what & 3)).fold(a & 0xffff_ffff, |r, k| {
                                    let low = (r ^ b >> k) & 1;
                                    (r >> 1) ^ (low * poly)
                                })
                            }
                            _ => return None,
                        }
                    }
                    _ => return None,
                };
                self.set(rd, v, wide);
            }
            // multiply
            0x1b if field(29, 2) == 0 && (wide || field(21, 3) == 0) && !(bit(15) && matches!(field(21, 3), 2 | 6)) => {
                let (a, b, c) = (self.r(rn, true), self.r(rm, true), self.r(field(10, 5) as usize, true));
                let product = match field(21, 3) {
                    0 => a.wrapping_mul(b),
                    1 => sext(a, 32).wrapping_mul(sext(b, 32)),
                    5 => (a & 0xffff_ffff).wrapping_mul(b & 0xffff_ffff),
                    2 => ((i128::from(a as i64) * i128::from(b as i64)) >> 64) as u64,
                    6 => ((u128::from(a) * u128::from(b)) >> 64) as u64,
                    _ => return None,
                };
                let high = matches!(field(21, 3), 2 | 6);
                let v = match (high, bit(15)) {
                    (true, _) => product,
                    (_, false) => c.wrapping_add(product),
                    (_, true) => c.wrapping_sub(product),
                };
                self.set(rd, v, wide);
            }
            _ => return None,
        }
        Some(())
    }

    fn logical(&mut self, op: u32, a: u64, b: u64, wide: bool) -> u64 {
        let v = match op {
            1 => a | b,
            2 => a ^ b,
            _ => a & b,
        };
        let v = if wide { v } else { v & 0xffff_ffff };
        if op == 3 {
            (self.n, self.z, self.c, self.v) = (v >> if wide { 63 } else { 31 } & 1 != 0, v == 0, false, false);
        }
        v
    }

    fn load_store(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (rt, rn) = (field(0, 5) as usize, field(5, 5) as usize);
        let vector = bit(26);
        if vector && w & 0xbe00_0000 == 0x0c00_0000 {
            return self.vector_load(mem, w);
        }
        if w & 0x3f00_0000 == 0x0800_0000 {
            return self.ordered(mem, w);
        }
        // with an order between threads, which there are none of
        if w & 0x3f20_0c00 == 0x1900_0000 && !(bit(31) && bit(23) && (bit(30) || bit(22))) {
            return self.load_store(mem, w & !0x3f00_0000 | 0x3800_0000);
        }
        if w & 0x3f20_0c00 == 0x3820_0000 {
            return self.atomic(mem, w);
        }
        // without privileges
        if w & 0x3f20_0c00 == 0x3800_0800 && w >> 22 != 0x3e2 {
            return self.load_store(mem, w & !0x800);
        }
        // pairs
        if w & 0x3a00_0000 == 0x2800_0000 {
            let (wide, load) = (bit(31), bit(22));
            if vector {
                return self.vector_pair(mem, w);
            }
            let same = rt == field(10, 5) as usize;
            if bit(30) && (wide || !load || field(23, 2) == 0) || load && same {
                return None;
            }
            let size = if wide { 8 } else { 4 };
            let offset = sext(u64::from(field(15, 7)), 7).wrapping_mul(size);
            let mode = field(23, 2);
            let moved = self.x[rn].wrapping_add(offset);
            let at = if mode == 1 { self.x[rn] } else { moved };
            for (k, r) in [(0, rt), (1, field(10, 5) as usize)] {
                let a = at.wrapping_add(k * size);
                if load {
                    let v = load_n(mem, a, size as usize)?;
                    self.set(r, if bit(30) { sext(v, 32) } else { v }, true);
                } else {
                    mem.write(a, &self.r(r, true).to_le_bytes()[..size as usize])?;
                }
            }
            if mode & 1 != 0 {
                self.x[rn] = moved;
            }
            return Some(());
        }
        // literal
        if w & 0x3b00_0000 == 0x1800_0000 {
            let at = self.pc.wrapping_sub(4).wrapping_add(sext(u64::from(field(5, 19)), 19) << 2);
            if vector {
                self.q[rt] = load_q(mem, at, 4 << field(30, 2))?;
                return Some(());
            }
            let v = match field(30, 2) {
                0 => load_n(mem, at, 4)?,
                1 => load_n(mem, at, 8)?,
                2 => sext(load_n(mem, at, 4)?, 32),
                _ => return Some(()), // prefetch
            };
            self.set(rt, v, true);
            return Some(());
        }
        if w & 0x3a00_0000 != 0x3800_0000 {
            return None;
        }
        // vectors: up to 16 bytes
        let scale = if vector { field(23, 1) << 2 | field(30, 2) } else { field(30, 2) };
        if scale > 4 {
            return None;
        }
        let size = 1usize << scale;
        let mut base = None;
        let at = if bit(24) {
            self.x[rn].wrapping_add(u64::from(field(10, 12)) << scale)
        } else if bit(21) {
            if bit(10) && scale == 3 && !vector {
                // ldraa, ldrab
                let offset = sext(u64::from(field(22, 1) << 9 | field(12, 9)), 10) << 3;
                let at = self.x[rn].wrapping_add(offset);
                let v = load_n(mem, at, 8)?;
                if bit(11) {
                    self.x[rn] = at;
                }
                self.set(rt, v, true);
                return Some(());
            }
            if field(10, 2) != 2 {
                return None;
            }
            let (v, kind) = (self.r(field(16, 5) as usize, true), field(13, 3));
            let v = match kind {
                2 => v & 0xffff_ffff,
                6 => sext(v, 32),
                3 | 7 => v,
                _ => return None,
            };
            self.x[rn].wrapping_add(v << if bit(12) { scale } else { 0 })
        } else {
            let moved = self.x[rn].wrapping_add(sext(u64::from(field(12, 9)), 9));
            match field(10, 2) {
                0 => moved,
                1 => {
                    base = Some(moved);
                    self.x[rn]
                }
                3 => {
                    base = Some(moved);
                    moved
                }
                _ => return None,
            }
        };
        if vector {
            if bit(22) {
                self.q[rt] = load_q(mem, at, size)?;
            } else {
                mem.write(at, &self.q[rt].to_le_bytes()[..size])?;
            }
            if let Some(b) = base {
                self.x[rn] = b;
            }
            return Some(());
        }
        match field(22, 2) {
            0 => mem.write(at, &self.r(rt, true).to_le_bytes()[..size])?,
            1 => {
                let v = load_n(mem, at, size)?;
                self.set(rt, v, true);
            }
            // prefetch
            2 if scale == 3 && base.is_none() => {}
            k if scale + k < 5 => {
                let v = sext(load_n(mem, at, size)?, 8 << scale);
                self.set(rt, v, k == 2);
            }
            _ => return None,
        }
        if let Some(b) = base {
            self.x[rn] = b;
        }
        Some(())
    }

    /// Two vector registers at once.
    fn vector_pair(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (first, second, rn) = (field(0, 5) as usize, field(10, 5) as usize, field(5, 5) as usize);
        let size = 4usize << field(30, 2);
        if size > 16 || field(22, 1) != 0 && first == second {
            return None;
        }
        let mode = field(23, 2);
        let moved = self.x[rn].wrapping_add(sext(u64::from(field(15, 7)), 7).wrapping_mul(size as u64));
        let at = if mode == 1 { self.x[rn] } else { moved };
        for (r, at) in [(first, at), (second, at.wrapping_add(size as u64))] {
            if field(22, 1) != 0 {
                self.q[r] = load_q(mem, at, size)?;
            } else {
                mem.write(at, &self.q[r].to_le_bytes()[..size])?;
            }
        }
        if mode & 1 != 0 {
            self.x[rn] = moved;
        }
        Some(())
    }

    /// `ldar`, `ldxr`, `stxr`, `cas` and their kin.
    fn ordered(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32| (w >> lo & 31) as usize;
        let (rt, rn, second, rs) = (field(0), field(5), field(10), field(16));
        let size = 1usize << (w >> 30);
        let (at, load) = (self.x[rn], bit(22));
        let mask = u64::MAX >> (64 - 8 * size.min(8));
        match (bit(23), bit(21)) {
            (true, false) if rs == 31 && second == 31 => {
                if load {
                    let v = load_n(mem, at, size)?;
                    self.set(rt, v, true);
                } else {
                    mem.write(at, &self.r(rt, true).to_le_bytes()[..size])?;
                }
            }
            // cas
            (true, true) if second == 31 => {
                let old = load_n(mem, at, size)?;
                if old == self.r(rs, true) & mask {
                    mem.write(at, &self.r(rt, true).to_le_bytes()[..size])?;
                }
                self.set(rs, old, true);
            }
            (false, true) if size < 4 => {
                // casp
                if rs & 1 != 0 || rt & 1 != 0 || second != 31 {
                    return None;
                }
                let size = 4 * size;
                let mask = u64::MAX >> (64 - 8 * size);
                let old = [load_n(mem, at, size)?, load_n(mem, at.wrapping_add(size as u64), size)?];
                if (0..2).all(|k| old[k] == self.r(rs + k, true) & mask) {
                    for k in 0..2 {
                        let at = at.wrapping_add((k * size) as u64);
                        mem.write(at, &self.r(rt + k, true).to_le_bytes()[..size])?;
                    }
                }
                self.set(rs, old[0], true);
                self.set(rs + 1, old[1], true);
            }
            (false, two) => {
                let next = at.wrapping_add(size as u64);
                if !two && second != 31 || load && (rs != 31 || two && rt == second) {
                    return None;
                }
                if load {
                    let v = (load_n(mem, at, size)?, if two { load_n(mem, next, size)? } else { 0 });
                    self.set(rt, v.0, true);
                    if two {
                        self.set(second, v.1, true);
                    }
                    self.exclusive = Some(at);
                    return Some(());
                }
                if rs != 31 && (rs == rt || rs == rn || two && rs == second) {
                    return None;
                }
                let done = self.exclusive.take() == Some(at);
                if done {
                    mem.write(at, &self.r(rt, true).to_le_bytes()[..size])?;
                    if two {
                        mem.write(next, &self.r(second, true).to_le_bytes()[..size])?;
                    }
                }
                self.set(rs, u64::from(!done), true);
            }
            _ => return None,
        }
        Some(())
    }

    /// `ldadd`, `swp` and their kin.
    fn atomic(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let field = |lo: u32| (w >> lo & 31) as usize;
        let (rt, rn, rs) = (field(0), field(5), field(16));
        let bits = 8u32 << (w >> 30);
        let size = bits as usize / 8;
        let old = load_n(mem, self.x[rn], size)?;
        let v = self.r(rs, true) & u64::MAX >> (64 - bits);
        let order = sext(old, bits).cmp(&sext(v, bits)).is_gt();
        let signed = (sext(old, bits) as i64) > sext(v, bits) as i64;
        let new = match w >> 12 & 15 {
            0 => old.wrapping_add(v),
            1 => old & !v,
            2 => old ^ v,
            3 => old | v,
            4 | 5 if signed == (w >> 12 & 1 == 0) => old,
            6 | 7 if order == (w >> 12 & 1 == 0) => old,
            4..=8 => v,
            // ldapr
            12 if rs == 31 && w >> 22 & 3 == 2 => {
                self.set(rt, old, true);
                return Some(());
            }
            _ => return None,
        };
        mem.write(self.x[rn], &new.to_le_bytes()[..size])?;
        self.set(rt, old, true);
        Some(())
    }

    /// `ld1` to `ld4`, `st1` to `st4`, `ld1r` and so on.
    fn vector_load(&mut self, mem: &mut impl Memory, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (rt, rn, rm) = (field(0, 5) as usize, field(5, 5) as usize, field(16, 5) as usize);
        let (load, full) = (bit(22), bit(30));
        let base = self.x[rn];
        if !bit(23) && rm != 0 || bit(31) {
            return None;
        }
        let bytes = if bit(24) {
            // one lane, or the same value in all
            let (code, size) = (field(13, 3), field(10, 2));
            let kinds = ((code & 1) << 1 | field(21, 1)) as usize + 1;
            let at = u32::from(full) << 3 | u32::from(bit(12)) << 2 | size;
            let (scale, k) = match code & 6 {
                0 => (0, at),
                2 if size & 1 == 0 => (1, at >> 1),
                4 if size == 0 => (2, at >> 2),
                4 if size == 1 && !bit(12) => (3, at >> 3),
                6 if load && !bit(12) => (size, 0),
                _ => return None,
            };
            let bytes = 1usize << scale;
            for n in 0..kinds {
                let (r, at) = ((rt + n) % 32, base.wrapping_add((n * bytes) as u64));
                if code & 6 == 6 {
                    let v = simd::repeat(load_n(mem, at, bytes)?, 8 << scale);
                    self.q[r] = if full { v } else { u128::from(v as u64) };
                } else if load {
                    self.q[r] = simd::with_lane(self.q[r], 8 << scale, k, load_n(mem, at, bytes)?);
                } else {
                    mem.write(at, &simd::lane(self.q[r], 8 << scale, k).to_le_bytes()[..bytes])?;
                }
            }
            kinds * bytes
        } else {
            let (count, kinds) = match field(12, 4) {
                0 => (1, 4),
                2 => (4, 1),
                4 => (1, 3),
                6 => (3, 1),
                7 => (1, 1),
                8 => (1, 2),
                10 => (2, 1),
                _ => return None,
            };
            if bit(21) || kinds > 1 && field(10, 2) == 3 && !full {
                return None;
            }
            let width = if full { 16 } else { 8 };
            let scale = field(10, 2);
            let size = 1usize << scale;
            for group in 0..count {
                let start = base.wrapping_add((group * width) as u64);
                let registers: Vec<usize> = (0..kinds).map(|n| (rt + group + n) % 32).collect();
                simd::structures(kinds, (width / size) as u32, |n, k, at| {
                    let (q, at) = (&mut self.q[registers[n]], start.wrapping_add(at * size as u64));
                    if load {
                        let old = if k == 0 { 0 } else { *q };
                        *q = simd::with_lane(old, 8 << scale, k, load_n(mem, at, size)?);
                    } else {
                        mem.write(at, &simd::lane(*q, 8 << scale, k).to_le_bytes()[..size])?;
                    }
                    Some(())
                })?;
            }
            count * kinds * width
        };
        if bit(23) {
            self.x[rn] = base.wrapping_add(if rm == 31 { bytes as u64 } else { self.x[rm] });
        }
        Some(())
    }

    /// Floating point, one number at a time.
    fn float(&mut self, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (rd, rn, rm) = (field(0, 5) as usize, field(5, 5) as usize, field(16, 5) as usize);
        // between a general register and a vector one (`fmov`)
        if w & 0x7f36_fc00 == 0x1e26_0000 {
            let (to_vector, a) = (bit(16), self.q[rn]);
            match (bit(31), field(22, 2), bit(19)) {
                (false, 0, false) if to_vector => self.q[rd] = u128::from(self.r(rn, false)),
                (false, 0, false) => self.set(rd, a as u32 as u64, true),
                (true, 1, false) if to_vector => self.q[rd] = u128::from(self.r(rn, true)),
                (true, 1, false) => self.set(rd, a as u64, true),
                (true, 2, true) if to_vector => self.q[rd] = simd::with_lane(self.q[rd], 64, 1, self.r(rn, true)),
                (true, 2, true) => self.set(rd, (a >> 64) as u64, true),
                (_, 3, false) if to_vector => self.q[rd] = u128::from(self.r(rn, true) as u16),
                (_, 3, false) => self.set(rd, u64::from(a as u16), true),
                _ => return None,
            }
            return Some(());
        }
        let size = match field(22, 2) {
            0 => 32,
            1 => 64,
            3 => 16,
            _ => return None,
        };
        let get = |cpu: &Cpu, r: usize| simd::lane(cpu.q[r], size, 0);
        let (a, b) = (get(self, rn), get(self, rm));
        let whole = if bit(31) { 64 } else { 32 };
        if !bit(24) && (!bit(21) || field(10, 6) == 0) {
            // to and from integers
            if w & 0xffff_fc00 == 0x1e7e_0000 {
                // fjcvtzs
                let (v, exact) = fp::to_int32(a);
                self.set(rd, u64::from(v), true);
                (self.n, self.z, self.c, self.v) = (false, exact, false, false);
                return Some(());
            }
            let fraction = if bit(21) { 0 } else { 64 - field(10, 6) };
            if fraction > whole {
                return None;
            }
            let (how, code) = (field(19, 2), field(16, 3));
            let how = match (code >> 1, how) {
                (0, 0) if bit(21) => Round::Even,
                (0, 1) if bit(21) => Round::Up,
                (0, 2) if bit(21) => Round::Down,
                (0, 3) => Round::Zero,
                (1, 0) => {
                    let v = self.r(rn, bit(31));
                    self.q[rd] = u128::from(fp::from_integer(v, whole, bit(16), fraction, size));
                    return Some(());
                }
                (2, 0) if bit(21) => Round::Away,
                _ => return None,
            };
            let v = fp::to_integer(a, size, whole, bit(16), fraction, how, Mode::Usual);
            self.set(rd, v, true);
            return Some(());
        }
        if bit(31) {
            return None;
        }
        let r = if bit(24) {
            // fmadd, fmsub, fnmadd, fnmsub
            let c = get(self, field(10, 5) as usize);
            let c = if bit(21) { fp::neg(c, size) } else { c };
            let a = if bit(21) != bit(15) { fp::neg(a, size) } else { a };
            fp::fused(c, a, b, size, Mode::Usual)
        } else {
            match field(10, 2) {
                1 | 3 => {
                    let holds = self.holds(field(12, 4));
                    if bit(11) {
                        if holds {
                            a
                        } else {
                            b
                        }
                    } else {
                        let v = if holds { fp::flags(a, b, size) } else { field(0, 4) };
                        self.flags(v);
                        return Some(());
                    }
                }
                2 => match field(12, 4) {
                    0 => fp::mul(a, b, size, Mode::Usual),
                    1 => fp::div(a, b, size, Mode::Usual),
                    2 => fp::add(a, b, size, Mode::Usual),
                    3 => fp::sub(a, b, size, Mode::Usual),
                    k @ 4..=7 => fp::pick(a, b, k & 1 == 0, k > 5, size, Mode::Usual),
                    8 => fp::neg(fp::mul(a, b, size, Mode::Usual), size),
                    _ => return None,
                },
                _ if bit(12) => {
                    if rn != 0 {
                        return None;
                    }
                    fp::constant(field(13, 8), size)
                }
                _ if bit(13) => {
                    if field(14, 2) != 0 || field(0, 3) != 0 || bit(3) && rm != 0 {
                        return None;
                    }
                    self.flags(fp::flags(a, if bit(3) { 0 } else { b }, size));
                    return Some(());
                }
                _ if bit(14) => match field(15, 6) {
                    0 => a,
                    1 => fp::abs(a, size),
                    2 => fp::neg(a, size),
                    3 => fp::sqrt(a, size),
                    k @ (4 | 5 | 7) => {
                        let to = [32, 64, 0, 16][k as usize - 4];
                        if to == size {
                            return None;
                        }
                        fp::convert(a, size, to)
                    }
                    k @ 16..=19 if size != 16 => fp::round_limited(a, small(k & 1 != 0), 32 << (k >> 1 & 1), size),
                    k => fp::round(a, round_by(k)?, size, Mode::Usual),
                },
                _ => return None,
            }
        };
        self.q[rd] = u128::from(r);
        Some(())
    }

    /// Integer operations on vectors.
    fn vector(&mut self, w: u32) -> Option<()> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (rd, rn, rm) = (field(0, 5) as usize, field(5, 5) as usize, field(16, 5) as usize);
        let (a, b, d) = (self.q[rn], self.q[rm], self.q[rd]);
        let (full, u, code) = (bit(30), bit(29), field(22, 2));
        let (size, width) = (8u32 << code, if full { 128 } else { 64 });
        // mov dN, vN.d[k]
        if w & 0xffe0_fc00 == 0x5e00_0400 {
            let scale = field(16, 5).trailing_zeros();
            if scale > 3 {
                return None;
            }
            self.q[rd] = u128::from(simd::lane(a, 8 << scale, field(16, 5) >> (scale + 1)));
            return Some(());
        }
        if let Some(v) = secret(w, d, a, b, self.q[field(10, 5) as usize]) {
            self.q[rd] = v;
            return Some(());
        }
        if bit(31) || bit(28) && !full {
            return None;
        }
        if let Some((r, size)) = self.newer(w) {
            self.q[rd] = match (bit(28), full) {
                (true, _) => u128::from(simd::lane(r, size, 0)),
                (_, true) => r,
                _ => u128::from(r as u64),
            };
            return Some(());
        }
        // one lane only (then `full` is set)
        let scalar = bit(28);
        if !bit(24) && !bit(23) && field(17, 5) == 16 && field(10, 2) == 2 && matches!(field(12, 5), 22 | 23) {
            // to another size
            let (large, odd) = (if bit(22) { 64 } else { 32 }, u);
            let half = |v: u128| if full && !scalar { (v >> 64) as u64 } else { v as u64 };
            if odd && (!bit(22) || bit(12)) || scalar && !odd {
                return None;
            }
            self.q[rd] = if bit(12) {
                let a = u128::from(half(a));
                simd::build(large, |k| fp::convert(simd::lane(a, large / 2, k), large / 2, large))
            } else {
                let one = |x| if odd { fp::convert_odd(x) } else { fp::convert(x, large, large / 2) };
                let v = (0..128 / large).fold(0, |v, k| simd::with_lane(v, large / 2, k, one(simd::lane(a, large, k))));
                match (scalar, full) {
                    (true, _) => v & 0xffff_ffff,
                    (_, true) => d & u128::from(u64::MAX) | v << 64,
                    _ => v,
                }
            };
            return Some(());
        }
        if scalar || bit(24) || bit(21) || !bit(10) || bit(15) || bit(22) {
            if let Some((r, size)) = self.float_lanes(w) {
                self.q[rd] = match (scalar, full) {
                    (true, _) => u128::from(simd::lane(r, size, 0)),
                    (_, true) => r,
                    _ => u128::from(r as u64),
                };
                return Some(());
            }
        }
        let upper = full && !scalar;
        if scalar {
            // only some have this form
            let what = field(11, 5);
            let known = if bit(24) {
                // shifts and products with a lane
                let shift = !bit(23) && bit(10);
                let long = field(16, 7) >= 64;
                shift
                    && (long && matches!((what, u), (0 | 2 | 4 | 6, _) | (8, true) | (10, _))
                        || matches!((what, u), (12, true) | (14, _) | (16 | 17, true) | (18 | 19, _)))
                    || !bit(10) && !u && matches!(field(12, 4), 3 | 7 | 11..=13)
            } else if bit(10) {
                bit(21)
                    && (matches!(what, 1 | 5 | 9 | 11 | 22) || code == 3 && matches!(what, 6 | 7 | 8 | 10 | 16 | 17))
            } else if bit(11) {
                let what = field(12, 5);
                match field(17, 5) {
                    16 => {
                        matches!((what, u), (3 | 7, _) | (20, _) | (18, true))
                            || code == 3 && matches!((what, u), (8 | 9, _) | (10, false) | (11, _))
                    }
                    24 => what == 27 && !u && code == 3,
                    _ => false,
                }
            } else {
                bit(21) && !u && matches!(field(12, 4), 9 | 11 | 13)
            };
            if !known {
                return None;
            }
        }
        let r = if !scalar && !bit(24) && !bit(21) && bit(10) && !bit(15) && code == 0 {
            // copies of a lane or a general register
            let scale = field(16, 5).trailing_zeros();
            if scale > 3 {
                return None;
            }
            let (size, k) = (8 << scale, field(16, 5) >> (scale + 1));
            match (u, field(11, 4)) {
                (true, from) if full => simd::with_lane(d, size, k, simd::lane(a, size, from >> scale)),
                (false, 0) if full || scale < 3 => simd::repeat(simd::lane(a, size, k), size),
                (false, 1) if full || scale < 3 => simd::repeat(self.r(rn, true), size),
                (false, 3) if full => simd::with_lane(d, size, k, self.r(rn, true)),
                (false, 5) if scale < if full { 3 } else { 2 } => {
                    self.set(rd, simd::signed(simd::lane(a, size, k), size) as u64, full);
                    return Some(());
                }
                (false, 7) if full == (scale == 3) => {
                    self.set(rd, simd::lane(a, size, k), true);
                    return Some(());
                }
                _ => return None,
            }
        } else if !scalar && !bit(24) && !bit(21) && !bit(15) && !bit(10) {
            match (u, code, bit(11)) {
                // ext
                (true, 0, _) if full || !bit(14) => simd::extract(a, b, field(11, 4), width),
                // tbl, tbx
                (false, 0, false) => {
                    let table: Vec<u8> =
                        (0..=field(13, 2) as usize).flat_map(|k| self.q[(rn + k) % 32].to_le_bytes()).collect();
                    simd::look_up(&table, b, if bit(12) { d } else { 0 })
                }
                (false, _, true) if full || code < 3 => simd::permute(field(12, 2), bit(14), a, b, size, width)?,
                _ => return None,
            }
        } else if !bit(24) && bit(21) && bit(10) {
            let what = field(11, 5);
            if !full && code == 3 && what != 3 {
                return None;
            }
            match what {
                23 if !u => simd::add_pairs(a, b, size, width),
                20 | 21 if code < 3 => {
                    let (x, y) = simd::pairs(a, b, size, width);
                    simd::same(what - 8, u, code, x, y, 0)?
                }
                19 if u && code != 0 => return None,
                _ => simd::same(what, u, code, a, b, d)?,
            }
        } else if !bit(24) && bit(21) && !bit(11) {
            let what = field(12, 4);
            self.q[rd] = if what == 14 && code == 3 && !u {
                let half = |v: u128| if upper { (v >> 64) as u64 } else { v as u64 };
                crypto::multiply(half(a), half(b))
            } else if matches!(what, 4 | 6) && code < 3 {
                let v = u128::from(simd::upper_halves(a, b, size, what == 6, u));
                if full {
                    d & u128::from(u64::MAX) | v << 64
                } else {
                    v
                }
            } else {
                simd::long(what, u, code, a, b, d, upper)?
            };
            if scalar {
                self.q[rd] &= u128::MAX >> (128 - 2 * size);
            }
            return Some(());
        } else if !bit(24) && field(17, 5) == 0b10000 && field(10, 2) == 2 {
            if code == 3 && !full {
                return None;
            }
            match (field(12, 5), u) {
                (0, false) if code < 3 => simd::reverse(a, size, 64),
                (0, true) if code < 2 => simd::reverse(a, size, 32),
                (1, false) if code == 0 => simd::reverse(a, 8, 16),
                (2, _) if code < 3 => simd::add_pairs_long(a, size, u),
                (6, _) if code < 3 => {
                    let sums = simd::add_pairs_long(a, size, u);
                    simd::same(16, false, code + 1, sums, d, 0)?
                }
                (4, true) if code < 3 => simd::leading_zeros(a, size),
                (5, false) if code == 0 => simd::count_ones(a),
                (5, true) if code == 0 => !a,
                (5, true) if code == 1 => simd::map(a, 8, |x| u64::from((x as u8).reverse_bits())),
                (4, false) if code < 3 => simd::leading_signs(a, size),
                (7, _) => simd::map(a, size, |x| {
                    let x = i128::from(simd::signed(x, size));
                    simd::clamp(if u { -x } else { x.abs() }, size, false)
                }),
                (18, true) | (20, _) if code < 3 => {
                    let v = simd::narrow_limited(a, size, !u || field(12, 5) == 18, u);
                    let v = if scalar { u128::from(v) & (u128::MAX >> (128 - size)) } else { u128::from(v) };
                    self.q[rd] = if upper { d & u128::from(u64::MAX) | v << 64 } else { v };
                    return Some(());
                }
                // shll
                (19, true) if code < 3 => {
                    let half = if full { (a >> 64) as u64 } else { a as u64 };
                    self.q[rd] = simd::map(simd::widen(half, size, false), 2 * size, |x| x << size);
                    return Some(());
                }
                (8, _) => simd::same(if u { 7 } else { 6 }, false, code, a, 0, 0)?,
                (9, false) => simd::same(17, true, code, a, 0, 0)?,
                // to a signed number an unsigned one, or the reverse
                (3, _) => simd::map2(a, d, size, |x, y| {
                    let signed = |v| i128::from(simd::signed(v, size));
                    let sum = if u { signed(x) + i128::from(y) } else { i128::from(x) + signed(y) };
                    simd::clamp(sum, size, u)
                }),
                (9, true) => simd::same(7, false, code, 0, a, 0)?,
                (10, false) => simd::same(6, false, code, 0, a, 0)?,
                (11, false) => simd::map(a, size, |x| simd::signed(x, size).unsigned_abs()),
                (11, true) => simd::map(a, size, u64::wrapping_neg),
                (18, false) if code < 3 => {
                    let v = u128::from(simd::narrow(a, size));
                    self.q[rd] = if full { d & u128::from(u64::MAX) | v << 64 } else { v };
                    return Some(());
                }
                _ => return None,
            }
        } else if !bit(24) && field(17, 5) == 0b11000 && field(10, 2) == 2 {
            // across the lanes
            if scalar {
                self.q[rd] = u128::from(simd::lane(a, 64, 0).wrapping_add(simd::lane(a, 64, 1)));
                return Some(());
            }
            if code == 3 || code == 2 && !full {
                return None;
            }
            let lanes = (0..width / size).map(|k| simd::lane(a, size, k));
            let number = |x: u64| if u { i128::from(x) } else { i128::from(simd::signed(x, size)) };
            let (v, size) = match field(12, 5) {
                3 => (lanes.map(number).sum::<i128>(), 2 * size),
                10 => (lanes.map(number).max()?, size),
                26 => (lanes.map(number).min()?, size),
                27 if !u => (lanes.map(number).sum::<i128>(), size),
                _ => return None,
            };
            v as u128 & (u128::MAX >> (128 - size))
        } else if bit(24) && !bit(23) && bit(10) {
            let imm = field(16, 7);
            if imm < 8 {
                // constants
                let v = field(16, 3) << 5 | field(5, 5);
                if bit(11) {
                    if scalar || u || field(12, 4) != 15 {
                        return None;
                    }
                    let v = simd::repeat(fp::constant(v, 16), 16);
                    self.q[rd] = if full { v } else { u128::from(v as u64) };
                    return Some(());
                }
                if scalar || field(12, 4) == 15 && u && !full {
                    return None;
                }
                match simd::constant(field(12, 4), u, v)? {
                    simd::Constant::Move(v) => v,
                    simd::Constant::Or(v) => d | v,
                    simd::Constant::Clear(v) => d & !v,
                }
            } else {
                let what = field(11, 5);
                if imm >= 64 && !full && what < 16 {
                    return None;
                }
                match simd::shift_by(what, u, imm, a, d, upper)? {
                    simd::Shifted::Whole(v) if what == 20 => {
                        self.q[rd] = v;
                        return Some(());
                    }
                    simd::Shifted::Whole(v) if scalar => v & (u128::MAX >> (128 - (8 << (imm >> 3).ilog2()))),
                    simd::Shifted::Whole(v) => v,
                    simd::Shifted::Narrow(v) => {
                        let v = u128::from(v);
                        self.q[rd] = if scalar {
                            v & (u128::MAX >> (128 - (8 << (imm >> 3).ilog2())))
                        } else if full {
                            d & u128::from(u64::MAX) | v << 64
                        } else {
                            v
                        };
                        return Some(());
                    }
                }
            }
        } else if bit(24) && !bit(10) && matches!(code, 1 | 2) {
            // by one lane
            let (h, l, m) = (u32::from(bit(11)), u32::from(bit(21)), u32::from(bit(20)));
            let (rm, k) = if code == 1 { (rm & 15, h << 2 | l << 1 | m) } else { (rm, h << 1 | l) };
            let b = simd::repeat(simd::lane(self.q[rm], size, k), size);
            match (field(12, 4), u) {
                (8, false) => simd::same(19, false, code, a, b, 0)?,
                (0 | 4, true) => simd::same(18, bit(14), code, a, b, d)?,
                (what @ (12 | 13), false) => simd::same(22, what == 13, code, a, b, 0)?,
                (what @ (2 | 6 | 10), _) | (what @ (3 | 7 | 11), false) => {
                    let what = [8, 9, 10, 11, 12, 13][(what >> 2 << 1 | what & 1) as usize];
                    self.q[rd] = simd::long(what, u, code, a, b, d, upper)?;
                    if scalar {
                        self.q[rd] &= u128::MAX >> (128 - 2 * size);
                    }
                    return Some(());
                }
                _ => return None,
            }
        } else {
            return None;
        };
        self.q[rd] = match (scalar && !bit(24), full) {
            (true, _) => u128::from(simd::lane(r, size, 0)),
            _ if scalar && !bit(10) => u128::from(simd::lane(r, size, 0)),
            (_, true) => r,
            _ => u128::from(r as u64),
        };
        Some(())
    }

    /// What later versions of the architecture added: the result, and the
    /// lane size.
    fn newer(&self, w: u32) -> Option<(u128, u32)> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (a, d) = (self.q[field(5, 5) as usize], self.q[field(0, 5) as usize]);
        let (scalar, full, u, code) = (bit(28), bit(30), bit(29), field(22, 2));
        let size = 8u32 << code;
        if bit(24) {
            // by one lane
            if field(12, 4) == 15 && !u && !bit(10) && !bit(22) && !scalar {
                // usdot, sudot
                let k = field(11, 1) << 1 | field(21, 1);
                let same = simd::repeat(simd::lane(self.q[field(16, 5) as usize], 32, k), 32);
                return Some((simd::dot_mixed(d, a, same, code == 2), 32));
            }
            if bit(10) || code != 1 && code != 2 {
                return None;
            }
            let (h, l) = (field(11, 1), field(21, 1));
            let (m, k) =
                if code == 1 { (field(16, 4), h << 2 | l << 1 | field(20, 1)) } else { (field(16, 5), h << 1 | l) };
            let b = self.q[m as usize];
            let same = simd::repeat(simd::lane(b, size, k), size);
            let r = match (field(12, 4), u) {
                (what @ (13 | 15), true) => simd::add_upper(d, a, same, size, what == 15),
                (14, _) if code == 2 && !scalar => simd::dot(d, a, same, u),
                (what @ (1 | 3 | 5 | 7), true) if code == 2 && full && !scalar && l == 0 => {
                    simd::complex(d, a, simd::repeat(simd::lane(b, 64, h), 64), what >> 1, 32, Mode::Usual)
                }
                (what @ (1 | 3 | 5 | 7), true) if code == 1 && !scalar && (full || h == 0) => {
                    let b = simd::repeat(simd::lane(self.q[field(16, 5) as usize], 32, h << 1 | l), 32);
                    simd::complex(d, a, b, what >> 1, 16, Mode::Usual)
                }
                _ => return None,
            };
            return Some((r, size));
        }
        let b = self.q[field(16, 5) as usize];
        if bit(21) || !bit(15) || !bit(10) {
            return None;
        }
        let r = match (field(11, 4), u) {
            (what @ (0 | 1), true) if code == 1 || code == 2 => simd::add_upper(d, a, b, size, what == 1),
            _ if scalar => return None,
            (2, _) if code == 2 => simd::dot(d, a, b, u),
            (3, false) if code == 2 => simd::dot_mixed(d, a, b, true),
            (4, _) if code == 2 && full => simd::matrix(d, a, b, [u, u]),
            (5, false) if code == 2 && full => simd::matrix(d, a, b, [true, false]),
            (what @ 8..=11, true) if matches!(code, 1 | 2) || code == 3 && full => {
                simd::complex(d, a, b, what & 3, size, Mode::Usual)
            }
            (what @ (12 | 14), true) if matches!(code, 1 | 2) || code == 3 && full => {
                simd::complex_add(a, b, what == 14, size, Mode::Usual)
            }
            _ => return None,
        };
        Some((r, size))
    }

    /// Floating point in the lanes of vectors: the result, and the lane size.
    fn float_lanes(&self, w: u32) -> Option<(u128, u32)> {
        let bit = |k: u32| w >> k & 1 != 0;
        let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
        let (a, b, d) = (self.q[field(5, 5) as usize], self.q[field(16, 5) as usize], self.q[field(0, 5) as usize]);
        let (scalar, full, u, other) = (bit(28), bit(30), bit(29), bit(23));
        // the forms for 16 bits: three of the same shape, one, across the lanes
        let half = !bit(24)
            && (bit(10) && !bit(21) && bit(22) && field(14, 2) == 0
                || field(10, 2) == 2 && field(17, 6) == 0x3c
                || field(10, 2) == 2 && field(17, 6) == 24 && !u && matches!(field(12, 5), 12 | 13 | 15));
        let size = if half {
            16
        } else if bit(22) {
            64
        } else {
            32
        };
        let width = if full { 128 } else { 64 };
        let mode = Mode::Usual;
        if bit(24) {
            if !other && bit(10) {
                // integers with some bits after the point
                let imm = field(16, 7);
                let size = 8 << (imm >> 3).checked_ilog2()?;
                if size < 16 || size == 64 && !full {
                    return None;
                }
                let fraction = 2 * size - imm;
                return match field(11, 5) {
                    28 => Some((simd::map(a, size, |x| fp::from_integer(x, size, u, fraction, size)), size)),
                    31 => {
                        let one = |x| fp::to_integer(x, size, size, u, fraction, Round::Zero, mode);
                        Some((simd::map(a, size, one), size))
                    }
                    _ => None,
                };
            }
            // by one lane
            let one = field(11, 1) << 2 | field(21, 1) << 1 | field(20, 1);
            let low = self.q[field(16, 4) as usize];
            if !bit(10) && field(22, 2) == 2 && !scalar && matches!((field(12, 4), u), (0 | 4, false) | (8 | 12, true))
            {
                // fmlal, fmlsl
                let a = if u { a >> (width / 2) } else { a };
                let b = simd::repeat(simd::lane(low, 16, one), 16);
                return Some((simd::fused_long(d, a, b, bit(14), mode), 32));
            }
            let (size, b) = if field(22, 2) == 0 {
                (16, simd::repeat(simd::lane(low, 16, one), 16))
            } else if other {
                let k = if size == 64 { field(11, 1) } else { field(11, 1) << 1 | field(21, 1) };
                (size, simd::repeat(simd::lane(b, size, k), size))
            } else {
                return None;
            };
            if bit(10) || u && field(12, 4) != 9 || size == 64 && (bit(21) || !full) {
                return None;
            }
            let (what, u, less) = match field(12, 4) {
                1 => (25, false, false),
                5 => (25, false, true),
                // (fmulx)
                9 => (27, !u, false),
                _ => return None,
            };
            return Some((simd::same_float(what, u, less, size, [a, b, d], width, mode)?, size));
        }
        if !bit(21) && !half || size == 64 && !full {
            return None;
        }
        if bit(10) {
            let what = if half { 24 + field(11, 3) } else { field(11, 5) };
            if !half && !bit(22) && !scalar && matches!((what, u), (29, false) | (25, true)) {
                let [a, b] = [a, b].map(|v| if u { v >> (width / 2) } else { v });
                return Some((simd::fused_long(d, a, b, other, mode), 32));
            }
            if scalar && !matches!((what, u, other), (28 | 29, ..) | (26, true, true) | (27 | 31, false, _)) {
                return None;
            }
            return Some((simd::same_float(what, u, other, size, [a, b, d], width, mode)?, size));
        }
        let what = field(12, 5);
        if field(17, 5) == 24 && field(10, 2) == 2 {
            // the lanes with each other
            let larger = !other;
            if !u && !half || !half && !scalar && (size == 64 || !full) {
                return None;
            }
            let lanes = if scalar { 2 } else { width / size };
            let mut v: Vec<u64> = (0..lanes).map(|k| simd::lane(a, size, k)).collect();
            while v.len() > 1 {
                let one = |v: &[u64]| match (what, other) {
                    (12 | 15, _) => Some(fp::pick(v[0], v[1], larger, what == 12, size, mode)),
                    (13, false) if scalar => Some(fp::add(v[0], v[1], size, mode)),
                    _ => None,
                };
                v = v.chunks(2).map(one).collect::<Option<_>>()?;
            }
            return Some((u128::from(v[0]), if scalar { size } else { 64 }));
        }
        if field(17, 5) != 16 && !half || field(10, 2) != 2 {
            return None;
        }
        let against = |test: fn(std::cmp::Ordering) -> bool| {
            simd::map(a, size, |x| if fp::compare(x, 0, size, mode).is_some_and(test) { u64::MAX } else { 0 })
        };
        let whole = |how| simd::map(a, size, |x| fp::to_integer(x, size, size, u, 0, how, mode));
        let r = match (what, other, u) {
            (12, true, false) => against(|o| o.is_gt()),
            (12, true, true) => against(|o| o.is_ge()),
            (13, true, false) => against(|o| o.is_eq()),
            (13, true, true) => against(|o| o.is_le()),
            (14, true, false) => against(|o| o.is_lt()),
            (26, false, _) => whole(Round::Even),
            (26, true, _) => whole(Round::Up),
            (27, false, _) => whole(Round::Down),
            (27, true, _) => whole(Round::Zero),
            (28, false, _) => whole(Round::Away),
            (29, false, _) => simd::map(a, size, |x| fp::from_integer(x, size, u, 0, size)),
            // (whole numbers: only with 32 bits)
            (28, true, root) if size == 32 && !scalar => simd::map(a, size, |x| fp::guess_fraction(x, root)),
            (29, true, root) => simd::map(a, size, |x| fp::guess(x, root, size, mode)),
            (31, true, false) if scalar => simd::map(a, size, |x| fp::exponent_guess(x, size)),
            _ if scalar => return None,
            (15, true, false) => simd::map(a, size, |x| fp::abs(x, size)),
            (15, true, true) => simd::map(a, size, |x| fp::neg(x, size)),
            (24 | 25, ..) => {
                let k = [[8, 9], [12, 0], [10, 11], [14, 15]][(what as usize - 24) * 2 + usize::from(u)];
                let how = round_by(k[usize::from(other)])?;
                simd::map(a, size, |x| fp::round(x, how, size, mode))
            }
            (31, true, true) => simd::map(a, size, |x| fp::sqrt(x, size)),
            (30 | 31, false, _) if !half => {
                simd::map(a, size, |x| fp::round_limited(x, small(u), 32 << (what & 1), size))
            }
            _ => return None,
        };
        Some((r, size))
    }
}

/// The rounding of `frint*`, by opcode.
/// `frint32x` and such: as usual, or toward zero.
fn small(usual: bool) -> Round {
    if usual {
        Round::Even
    } else {
        Round::Zero
    }
}

fn round_by(code: u32) -> Option<Round> {
    Some(match code {
        8 | 14 | 15 => Round::Even,
        9 => Round::Up,
        10 => Round::Down,
        11 => Round::Zero,
        12 => Round::Away,
        _ => return None,
    })
}

/// AES, SHA and what else exists for them.
fn secret(w: u32, d: u128, n: u128, m: u128, third: u128) -> Option<u128> {
    let field = |lo: u32, len: u32| w >> lo & ((1 << len) - 1);
    match (w >> 21, field(10, 6)) {
        (0x271, k) if w & 0xffff_cc00 == 0x4e28_4800 => Some(match k >> 2 & 3 {
            0 => crypto::aes_round(d ^ n, false),
            1 => crypto::aes_round(d ^ n, true),
            k => crypto::aes_mix(n, k == 3),
        }),
        (0x2f0, k) if k & 0x23 == 0 => crypto::sha(k >> 2, d, n, m),
        (0x2f1, 2) if field(16, 5) == 8 => Some(crypto::sha1h(n)),
        (0x2f1, 6) if field(16, 5) == 8 => Some(crypto::sha1su1(d, n)),
        (0x2f1, 10) if field(16, 5) == 8 => Some(crypto::sha256su0(d, n)),
        (0x673, k @ 0x20..=0x23) => crypto::sha512(k & 3, d, n, m),
        (0x672, k) if k & 0x30 == 0x20 => Some(crypto::sm3_round(k & 3, d, n, simd::lane(m, 32, k >> 2 & 3) as u32)),
        (0x672, k) if k & 0x20 == 0 => Some(crypto::sm3ss1(n, m, third)),
        (0x673, k @ (0x30 | 0x31)) => Some(crypto::sm3_message(k == 0x31, d, n, m)),
        (0x673, 0x32) => Some(crypto::sm4(n, m, true)),
        (0x676, 0x21) if field(16, 5) == 0 => Some(crypto::sm4(d, n, false)),
        (0x676, 0x20) if field(16, 5) == 0 => crypto::sha512(4, d, n, m),
        (0x670, k) if k & 0x20 == 0 => Some(n ^ m ^ third),
        (0x671, k) if k & 0x20 == 0 => Some(n ^ m & !third),
        (0x674, k) => Some(simd::map(n ^ m, 64, |x| x.rotate_right(k))),
        _ => None,
    }
}

fn rev16_high(a: u64, wide: bool) -> u64 {
    if wide {
        u64::from(((a >> 32) as u32).swap_bytes().rotate_left(16)) << 32
    } else {
        0
    }
}

fn load_q(mem: &impl Memory, at: u64, size: usize) -> Option<u128> {
    let mut b = [0; 16];
    mem.read(at, b.get_mut(..size)?)?;
    Some(u128::from_le_bytes(b))
}

fn load_n(mem: &impl Memory, at: u64, size: usize) -> Option<u64> {
    let mut b = [0; 8];
    mem.read(at, &mut b[..size])?;
    Some(u64::from_le_bytes(b))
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

    fn run(code: &[u32], x0: u64, x1: u64) -> u64 {
        let ret = 0xd65f_03c0;
        let code = code.iter().chain([&ret]).flat_map(|w| w.to_le_bytes()).collect();
        let mut mem = Code(code, vec![0; 256]);
        let mut cpu = Cpu::new();
        (cpu.x[0], cpu.x[1], cpu.x[SP]) = (x0, x1, 0x1080);
        cpu.run(&mut mem, 0, 0xffff_0000, 1000).unwrap();
        cpu.x[0]
    }

    #[test]
    fn instructions() {
        let big = 0x1234_5678_9abc_def0;
        assert_eq!(run(&[0x9ac1_2c00], big, 13), big.rotate_right(13)); // ror x0, x0, x1
        assert_eq!(run(&[0x93c0_5c00], big, 0), big.rotate_right(23)); // ror x0, x0, #23
        assert_eq!(run(&[0xca41_5c00], big, big), big ^ big >> 23); // eor x0, x0, x1, lsr #23
        assert_eq!(run(&[0x9b01_7c00], big, 7), big.wrapping_mul(7)); // mul x0, x0, x1
        assert_eq!(run(&[0xd348_3c00], big, 0), 0xde); // ubfx x0, x0, #8, #8
        assert_eq!(run(&[0xb378_1c20], big, 0x55), big & !0xff00 | 0x5500); // bfi x0, x1, #8, #8
        assert_eq!(run(&[0x9240_0c00], big, 0), 0); // and x0, x0, #0xf
        assert_eq!(run(&[0xaa21_03e0], 0, 5), !5); // mvn x0, x1
        assert_eq!(run(&[0x4b01_0000], 3, 5), 0xffff_fffe); // sub w0, w0, w1
        assert_eq!(run(&[0xa9bf_07e0, 0xa8c1_03e1], 3, 5), 5); // stp x0, x1, [sp, #-16]!; ldp x1, x0, [sp], #16
        assert_eq!(run(&[0xeb01_001f, 0x9a81_3000], 9, 5), 5); // cmp x0, x1; csel x0, x0, x1, lo
                                                               // cbz x0, +8; mov x0, #1
        assert_eq!(run(&[0xb400_0040, 0xd280_0020], 0, 0), 0);
        assert_eq!(run(&[0xb400_0040, 0xd280_0020], 7, 0), 1);
    }

    #[test]
    fn vectors() {
        let (a, b) = (0x0102_0304_0506_0708, 0xff00_ff00_1111_2222);
        // fmov d1, x0; fmov d2, x1; ..; fmov x0, d0
        let run = |w: u32| run(&[0x9e67_0001, 0x9e67_0022, w, 0x9e66_0000], a, b);
        assert_eq!(run(0x6e22_1c20), a ^ b); // eor v0.16b, v1.16b, v2.16b
        assert_eq!(run(0x2e22_c020), 0x0055_0066_00ee_0110); // umull v0.8h, v1.8b, v2.8b
        assert_eq!(run(0x0e31_b820), 36); // addv b0, v1.8b
        assert_eq!(run(0x6f3d_0420), 0x0020_4060_00a0_c0e1); // ushr v0.4s, v1.4s, #3
    }

    #[test]
    fn floating_point() {
        // fmov d1, x0; fmov d2, x1; ..
        let (a, b) = (1.25f64.to_bits(), (-3.5f64).to_bits());
        let run = |code: &[u32]| run(&[&[0x9e67_0001, 0x9e67_0022], code].concat(), a, b);
        assert_eq!(run(&[0x1e62_2820, 0x9e66_0000]), (-2.25f64).to_bits()); // fadd d0, d1, d2; fmov x0, d0
        assert_eq!(run(&[0x1e62_2820, 0x9e78_0000]), -2i64 as u64); // fadd ..; fcvtzs x0, d0
        assert_eq!(run(&[0x1e62_2020, 0x9a9f_d7e0]), 1); // fcmp d1, d2; cset x0, gt
    }

    #[test]
    fn later_additions() {
        let run = |w: u32, a, b| run(&[0x9e67_0001, 0x9e67_0022, 0x2f00_e400, w, 0x9e66_0000], a, b);
        let two = |a: f32, b: f32| u64::from(b.to_bits()) << 32 | u64::from(a.to_bits());
        assert_eq!(run(0x0e82_9420, 0x01ff_0203_0405_0607, 0x0102_0304_0101_0101), 17 << 32 | 22); // sdot
        assert_eq!(run(0x2e42_8420, 0x4000_c000_7fff_0001, 0x4000_4000_7fff_4000), 0x2000_e000_7ffe_0001); // sqrdmlah
        assert_eq!(run(0x2e82_c420, two(1.0, 2.0), two(3.0, 4.0)), two(3.0, 4.0)); // fcmla, #0
        assert_eq!(run(0x2e82_dc20, two(1.0, 2.0), two(3.0, 4.0)), two(8.0, -6.0)); // fcmla, #270
        assert_eq!(run(0x0e22_dc20, two(0.0, 2.0), two(f32::INFINITY, 4.0)), two(2.0, 8.0)); // fmulx
        assert_eq!(run(0x0e22_fc20, two(2.0, 0.5), two(0.5, 3.0)), two(1.0, 0.5)); // frecps
        assert_eq!(run(0x0ea1_d820, two(2.0, -4.0), 0), two(0.499_023_44, -0.249_511_72)); // frecpe
        assert_eq!(run(0x2ea1_d820, two(4.0, -4.0), 0), 0x7fc0_0000_3eff_8000); // frsqrte
    }

    #[test]
    fn halves_and_others() {
        // fmov h0, w0; fmov h1, w1; ..
        let half = |code: &[u32], a, b| run(&[&[0x1ee7_0000, 0x1ee7_0021], code].concat(), a, b);
        assert_eq!(half(&[0x1ee1_2800, 0x1ee6_0000], 0x3c00, 0x4100), 0x4300); // fadd h0, h0, h1; fmov w0, h0
        assert_eq!(half(&[0x1ee2_4000, 0x9e66_0000], 0x4100, 0), u64::from(2.5f32.to_bits())); // fcvt s0, h0
        assert_eq!(half(&[0x1ef8_0000], 0xc500, 0), u64::from(-5i32 as u32)); // fcvtzs w0, h0
                                                                              // fmov d0, x0; fjcvtzs w0, d0
        assert_eq!(run(&[0x9e67_0000, 0x1e7e_0000], 4_294_967_301.5f64.to_bits(), 0), 5);
        // fmov d1, x0; fmov d2, x1; movi d0, #0; usdot v0.4s, v1.16b, v2.16b; fmov x0, d0
        let bytes = run(&[0x9e67_0001, 0x9e67_0022, 0x2f00_e400, 0x4e82_9c20, 0x9e66_0000], 0xff, 0xff);
        assert_eq!(bytes, u64::from(-255i32 as u32));
        // str x1, [x0, #8]; mov x1, x0; ldraa x0, [x1, #8]!; add x0, x0, x1
        assert_eq!(run(&[0xf900_0401, 0xaa00_03e1, 0xf820_1c20, 0x8b01_0000], 0x1000, 7), 0x100f);
        // pacia x0, x1; retaa
        assert_eq!(run(&[0xdac1_0020, 0xd65f_0bff], 5, 0), 5);
    }

    #[test]
    fn exclusive_and_atomic() {
        // stxr w3, x1, [x0]; mov x0, x3
        assert_eq!(run(&[0xc803_7c01, 0xaa03_03e0], 0x1000, 7), 1);
        // ldxr x2, [x0]; stxr w3, x1, [x0]; ldr x4, [x0]; add x0, x3, x4
        assert_eq!(run(&[0xc85f_7c02, 0xc803_7c01, 0xf940_0004, 0x8b04_0060], 0x1000, 7), 7);
        // ldadd x1, x2, [x0], twice; mov x0, x2
        assert_eq!(run(&[0xf821_0002, 0xf821_0002, 0xaa02_03e0], 0x1000, 7), 7);
        // ldsminb w1, w2, [x0]; ldrsb x0, [x0]: the smaller of 0 and -16
        assert_eq!(run(&[0x3821_5002, 0x3980_0000], 0x1000, 0xf0), -16i64 as u64);
        // ld1 {v0.16b}, [x0], #16
        assert_eq!(run(&[0x4cdf_7000], 0x1000, 0), 0x1010);
    }

    #[test]
    fn stays_in_its_memory() {
        let mut mem = Code([0xf940_0000u32, 0x1400_0000].iter().flat_map(|w| w.to_le_bytes()).collect(), vec![0; 16]);
        let mut cpu = Cpu::new();
        assert!(cpu.run(&mut mem, 0, 0xffff_0000, 100).is_none()); // ldr x0, [x0]
        assert!(cpu.run(&mut mem, 4, 0xffff_0000, 100).is_none()); // b .
    }
}
