//! Scripts that only a modified Frida gadget can load.
//!
//! Some gadgets are built from a QuickJS whose instructions are numbered
//! differently, and whose reader decrypts the strings of a script.  The
//! gadget holds all it takes to undo both.  It is only read here, never
//! loaded or started:
//!
//! * QuickJS describes every instruction in a table (`opcode_info`) and
//!   jumps to its code through another.  The code is compared with that of
//!   Frida's own gadget of the same release, instruction by instruction.
//! * The function that reads a string is found by trying, and run by a small
//!   interpreter ([`a64`], [`a32`]) on every string of the script.
//!
//! The script is then rewritten as the unmodified release would have it.
//! That is for the format of Frida 16.2 to 17.23; for others only the opcodes
//! are compared, and the gadget's own loader reads the script ([`load`]).

mod a32;
mod a64;
mod crypto;
mod elf;
mod fp;
mod load;
mod simd;

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};

use crate::bytecode::heap::Image;
use crate::bytecode::tables::{OpInfo, FRIDA, FRIDA_2020_09, FRIDA_2026, OLD_FRIDA};

use elf::Library;

/// The opcodes of some releases.
#[derive(Clone, Copy)]
struct Set {
    ops: &'static [OpInfo],
    /// The first temporary opcode, and how many there are: `opcode_info`
    /// describes them too, but the numbering of finished code skips them.
    temp: usize,
    temps: usize,
    /// The first release that may have them, and the last (roughly: this only
    /// tells the gadget's own version from other numbers).
    since: [u32; 3],
    until: [u32; 3],
    /// What to compare a gadget with that does not tell its release.
    usual: &'static [&'static str],
}

const LAST: u32 = u32::MAX;
/// Frida 16.2 to 17.23: the only ones whose scripts can be rewritten.
const CURRENT: Set = Set {
    ops: &FRIDA,
    temp: 0xb6,
    temps: 19,
    since: [16, 2, 2],
    until: [17, 23, LAST],
    usual: &["17.2.10", "16.7.19"],
};
const SETS: [Set; 4] = [
    CURRENT,
    Set { ops: &OLD_FRIDA, temp: 0xb4, temps: 15, since: [14, 1, 0], until: [16, 2, 1], usual: &["16.1.11", "15.2.2"] },
    Set { ops: &FRIDA_2026, temp: 0xb2, temps: 19, since: [17, 24, 0], until: [LAST; 3], usual: &["17.25.0"] },
    Set { ops: &FRIDA_2020_09, temp: 0xb5, temps: 16, since: [14, 0, 0], until: [14, 2, 17], usual: &["14.0.0"] },
];

impl Set {
    /// Opcodes of finished code.
    fn len(&self) -> usize {
        self.ops.len() - self.temps
    }

    /// Opcode `op` of finished code.
    fn info(&self, op: usize) -> &'static OpInfo {
        &self.ops[if op < self.temp { op } else { op + self.temps }]
    }
}

/// Instructions compared per opcode.
const COMPARED: usize = 64;
/// Two pieces of code less alike than this are not taken for the same.
const ALIKE: f64 = 0.6;
/// Differences below this do not decide between two opcodes.
const TIE: f64 = 0.02;
/// Below this a match is poor, and has to be better than others by `CLEAR`.
const GOOD: f64 = 0.8;
const CLEAR: f64 = 0.3;
/// What code in another order loses against the same code in order.
const MOVED: f64 = 0.03;

fn info_bytes(i: &OpInfo) -> [u8; 4] {
    [i.size, i.n_pop, i.n_push, i.fmt as u8]
}

// -------------------------------------------------------- interpreter --

/// What a piece of code does, without what differs between two builds:
/// addresses, and places in the stack frame.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Body {
    tokens: Vec<u64>,
    /// The places in the frame, in order.
    frame: Vec<u32>,
    /// The numbers of its own opcodes it compares with, in order.
    tests: Vec<usize>,
}

/// The QuickJS interpreter of a gadget.
struct Interpreter<'a> {
    lib: &'a Library<'a>,
    set: Set,
    /// `opcode_info`, by opcode of finished code.
    info: Vec<[u8; 4]>,
    /// The code of every opcode.
    code: Vec<u64>,
    /// The code of unused opcodes.
    unused: u64,
    /// 32-bit code that is not Thumb.
    arm: bool,
    /// Registers that point into the stack frame.
    frame: Vec<u32>,
}

fn hash(v: &impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

impl<'a> Interpreter<'a> {
    fn new(lib: &'a Library<'a>) -> Option<Interpreter<'a>> {
        let (set, info) = Interpreter::find_info(lib)?;
        let mut best: Option<((i64, i64), Vec<u64>, u64)> = None;
        let addrs: Vec<(u64, u64)> = lib.pointers.iter().map(|(&a, &b)| (a, b)).collect();
        for run in runs(&addrs, lib.pointer() as u64) {
            for w in run.windows(256) {
                let (lo, hi) = w.iter().fold((u64::MAX, 0), |(l, h), x| (l.min(x.1), h.max(x.1)));
                if hi - lo > 0x4_0000 {
                    continue;
                }
                let code: Vec<u64> = w.iter().map(|x| x.1).collect();
                let mut count: HashMap<u64, usize> = HashMap::new();
                code.iter().for_each(|c| *count.entry(*c).or_default() += 1);
                let unused = *count.iter().max_by_key(|(a, n)| (**n, **a))?.0;
                // opcodes that share their code have the same operands
                let mut kinds: HashMap<u64, HashSet<(u8, u8)>> = HashMap::new();
                for (c, i) in code.iter().zip(&info).filter(|(c, _)| **c != unused) {
                    kinds.entry(*c).or_default().insert((i[0], i[3]));
                }
                let mixed: usize = kinds.values().map(|k| k.len() - 1).sum();
                let past = code[set.len()..].iter().filter(|c| **c == unused).count();
                let key = (mixed as i64 - 3 * past as i64, -(kinds.len() as i64));
                if best.as_ref().map_or(true, |b| key < b.0) {
                    best = Some((key, code, unused));
                }
            }
        }
        let (_, code, unused) = best?;
        // the function sets up its frame before the first opcode
        let first = *code.iter().min()?;
        // (addresses of labels do not tell Thumb from ARM: there nearly
        // every instruction starts with "always")
        let always = |a: &&u64| lib.value(**a & !3, 4).is_some_and(|w| w >> 28 == 14);
        let arm =
            lib.arm32 && code.iter().all(|a| a & 3 == 0) && code.iter().filter(always).count() * 4 > code.len() * 3;
        let (step, mut frame) = if lib.arm32 {
            (if arm { 4 } else { 2 }, if arm { vec![11, 13] } else { vec![7, 13] })
        } else {
            (4, vec![29, 31])
        };
        let setup = |a: u64| {
            let w = lib.value(a, step as usize)? as u32;
            if !lib.arm32 {
                // add xN, sp, #..
                return (w & 0xff80_03e0 == 0x9100_03e0 && (19..29).contains(&(w & 31))).then_some(w & 31);
            }
            if arm {
                // the same in ARM code
                let r = w >> 12 & 15;
                return ((w & 0xffff_0000 == 0xe28d_0000 || w & 0xffff_0fff == 0xe1a0_000d) && (4..12).contains(&r))
                    .then_some(r);
            }
            // add rN, sp, #..; mov rN, sp
            let r = if w >> 11 == 0b10101 { w >> 8 & 7 } else { w & 7 | w >> 4 & 8 };
            ((w >> 11 == 0b10101 || w & 0xff78 == 0x4668) && (4..12).contains(&r)).then_some(r)
        };
        frame.extend((1..0x1000).map_while(|k| first.checked_sub(step * k)).find_map(setup));
        Some(Interpreter { lib, set, info, code, unused, arm, frame })
    }

    /// `opcode_info`: the entries of the stock table, in any order.
    fn find_info(lib: &Library) -> Option<(Set, Vec<[u8; 4]>)> {
        SETS.iter().find_map(|set| Some((*set, Interpreter::info_of(lib, set)?)))
    }

    fn info_of(lib: &Library, set: &Set) -> Option<Vec<[u8; 4]>> {
        let mut want: HashMap<[u8; 4], i32> = HashMap::new();
        set.ops.iter().for_each(|i| *want.entry(info_bytes(i)).or_default() += 1);
        let n = set.ops.len();
        let known = |w: &[u8]| w[0] < 12 && w[3] < 40 && want.contains_key(w);
        for s in &lib.segments {
            let d = lib.contents(s).0;
            for shift in 0..4.min(d.len()) {
                let words: Vec<&[u8]> = d[shift..].chunks_exact(4).collect();
                let mut from = 0;
                for (k, ok) in words.iter().map(|w| known(w)).chain([false]).enumerate() {
                    if ok {
                        continue;
                    }
                    for table in words[from..k].windows(n) {
                        let mut left = want.clone();
                        let fits = table.iter().all(|w| {
                            let c = left.get_mut(*w).unwrap();
                            *c -= 1;
                            *c >= 0
                        });
                        if fits {
                            let entry = |k: usize| table[k].try_into().unwrap();
                            return Some(
                                (0..n).filter(|k| !(set.temp..set.temp + set.temps).contains(k)).map(entry).collect(),
                            );
                        }
                    }
                    from = k + 1;
                }
            }
        }
        None
    }

    fn used(&self, op: usize) -> bool {
        self.code[op] != self.unused
    }

    /// The code at `addr`, up to the jump to the next opcode.  `own`: the
    /// numbers of its opcodes, which some pass on or count from.
    fn body(&self, addr: u64, limit: usize, own: &[usize], calls: bool) -> Body {
        if self.lib.arm32 {
            return if self.arm {
                self.arm_body(addr, limit, own, calls)
            } else {
                self.thumb_body(addr, limit, own, calls)
            };
        }
        let mut b = Body::default();
        let (mut at, mut seen, mut pages) = (addr, HashSet::from([u64::MAX]), 0u32);
        let mut later = VecDeque::new();
        while b.tokens.len() < limit {
            if !seen.insert(at) {
                // what the branches on the way lead to
                let Some(next) = later.pop_front() else { break };
                at = next;
                continue;
            }
            let Some(w) = self.lib.value(at, 4).map(|w| w as u32) else { break };
            let target = at.wrapping_add((((w << 6) as i32 >> 4) as i64) as u64);
            if w >> 26 == 5 {
                at = target;
                continue;
            }
            at = at.wrapping_add(4);
            let base = w >> 5 & 31;
            let page = pages >> base & 1 != 0;
            let frame = calls && self.frame.contains(&base);
            let test = (w >> 10 & 0xfff) as usize;
            if w & 0xffc0_001f == 0x7100_001f && own.contains(&test) && !b.tests.contains(&test) {
                b.tests.push(test);
            }
            let mut place = |mask: u32, lo: u32, len: u32| {
                b.frame.push(w >> lo & ((1 << len) - 1));
                w & mask
            };
            let (kind, token) = if w >> 26 == 0x25 {
                (1, if calls { hash(&self.body(target, 12, &[], false).tokens) } else { 0 })
            } else if w & 0xff00_0010 == 0x5400_0000 {
                (2, u64::from(w & 15))
            } else if w & 0x7e00_0000 == 0x3400_0000 {
                (3, u64::from(w & 0xff00_001f))
            } else if w & 0x7e00_0000 == 0x3600_0000 {
                (4, u64::from(w & 0xfff8_001f))
            } else if w & 0x1f00_0000 == 0x1000_0000 {
                pages |= 1 << (w & 31);
                (5, u64::from(w & 0x8000_001f))
            } else if page && w & 0x7f80_0000 == 0x1100_0000 {
                (6, u64::from(w & 31))
            } else if page && w & 0x3b00_0000 == 0x3900_0000 {
                (7, u64::from(w & 0xffc0_03ff))
            } else if w & 0x7f80_0000 == 0x5280_0000 && own.contains(&((w >> 5 & 0xffff) as usize)) {
                (8, u64::from(w & 31))
            } else if w & 0x5fc0_0000 == 0x5100_0000 && own.len() > 1 && own.contains(&((w >> 10 & 0xfff) as usize)) {
                (13, u64::from(w & 0x3ff))
            } else if frame && w & 0x3b00_0000 == 0x3900_0000 {
                (9, u64::from(place(0xffc0_03ff, 10, 12)))
            } else if frame && w & 0x3a00_0000 == 0x2800_0000 {
                (10, u64::from(place(0xffc0_7fff, 15, 7)))
            } else if frame && w & 0x7f80_0000 == 0x1100_0000 {
                (11, u64::from(place(0xffc0_03ff, 10, 12)))
            } else if frame && w & 0x3b20_0000 == 0x3800_0000 {
                (12, u64::from(place(0xffe0_0fff, 12, 9)))
            } else {
                (0, u64::from(w))
            };
            b.tokens.push(hash(&(kind, token)));
            if calls {
                let near = |v: u32, bits: u32| i64::from((v << (32 - bits)) as i32 >> (32 - bits)) as u64;
                match kind {
                    2 | 3 => later.push_back(at.wrapping_add(near((w >> 5 & 0x7_ffff) << 2, 21)).wrapping_sub(4)),
                    4 => later.push_back(at.wrapping_add(near((w >> 5 & 0x3fff) << 2, 16)).wrapping_sub(4)),
                    _ => {}
                }
            }
            // br, ret
            if w & 0xffff_fc1f == 0xd61f_0000 || w & 0xffff_fc1f == 0xd65f_0000 {
                at = u64::MAX;
            }
        }
        b
    }

    /// The same for 32-bit ARM code.
    fn arm_body(&self, addr: u64, limit: usize, own: &[usize], calls: bool) -> Body {
        let mut b = Body::default();
        let (mut at, mut seen) = (addr, HashSet::from([u64::MAX]));
        let mut later = VecDeque::new();
        while b.tokens.len() < limit {
            if !seen.insert(at) {
                let Some(next) = later.pop_front() else { break };
                at = next;
                continue;
            }
            let Some(w) = self.lib.value(at, 4).map(|w| w as u32) else { break };
            let target = at.wrapping_add(8).wrapping_add((((w << 8) as i32 >> 6) as i64) as u64) & 0xffff_ffff;
            if w >> 24 == 0xea {
                at = target;
                continue;
            }
            at = at.wrapping_add(4);
            let (rn, always) = (w >> 16 & 15, w >> 28 == 14);
            let frame = calls && self.frame.contains(&rn);
            // an unrotated constant
            let number = (w & 0xf00 == 0).then_some((w & 0xff) as usize);
            let is_own = number.is_some_and(|n| own.contains(&n));
            if let Some(n) = number.filter(|n| w & 0x0ff0_f000 == 0x0350_0000 && is_own && !b.tests.contains(n)) {
                b.tests.push(n);
            }
            let (kind, token) = if w >> 25 == 0x7d || w >> 24 & 15 == 11 {
                let body = |to| {
                    if w >> 28 == 15 {
                        self.thumb_body(to, 12, &[], false)
                    } else {
                        self.arm_body(to, 12, &[], false)
                    }
                };
                (1, if calls { hash(&body(target).tokens) } else { 0 })
            } else if w >> 24 & 15 == 10 {
                if calls {
                    later.push_back(target);
                }
                (2, u64::from(w >> 28))
            } else if w & 0x0f7f_0000 == 0x051f_0000 {
                // a constant next to the code
                (5, u64::from(w & 0xf000_f000))
            } else if matches!(w & 0x0fff_0000, 0x028f_0000 | 0x024f_0000) {
                (6, u64::from(w & 0xf000_f000))
            } else if w & 0x0ff0_0000 == 0x0340_0000 || w & 0x0ff0_0000 == 0x0300_0000 && w & 0xf_0e00 != 0 {
                // half of an address
                (7, u64::from(w & 0xfff0_f000))
            } else if w & 0x0fef_0000 == 0x03a0_0000 && is_own {
                (8, u64::from(w & 0xfff0_f000))
            } else if w & 0x0fe0_0000 == 0x0240_0000 && own.len() > 1 && is_own {
                (13, u64::from(w & 0xffff_f000))
            } else if frame && w & 0x0e00_0000 == 0x0400_0000 {
                b.frame.push(w & 0xfff | w >> 11 & 0x1000);
                (9, u64::from(w & 0xff7f_f000))
            } else if frame && w & 0x0e40_0090 == 0x0040_0090 {
                b.frame.push(w >> 4 & 0xf0 | w & 15 | w >> 11 & 0x1000);
                (10, u64::from(w & 0xff7f_f0f0))
            } else if frame && w & 0x0f00_0e00 == 0x0d00_0a00 {
                b.frame.push((w & 0xff) << 2 | w >> 11 & 0x1000);
                (11, u64::from(w & 0xff7f_ff00))
            } else if frame && matches!(w & 0x0fe0_0000, 0x0280_0000 | 0x0240_0000) {
                b.frame.push(w & 0xfff);
                (12, u64::from(w & 0xffff_f000))
            } else {
                (0, u64::from(w))
            };
            b.tokens.push(hash(&(kind, token)));
            // bx; what else writes the program counter: mov, ldr, pop
            let leaves = w & 0x0fff_fff0 == 0x012f_ff10
                || w & 0x0c00_f000 == 0x0000_f000 && w >> 23 & 3 != 2 && w & 0x90 != 0x90
                || w & 0x0c10_f000 == 0x0410_f000
                || w & 0x0e10_8000 == 0x0810_8000;
            if always && leaves {
                at = u64::MAX;
            }
        }
        b
    }

    /// The same for Thumb.
    fn thumb_body(&self, addr: u64, limit: usize, own: &[usize], calls: bool) -> Body {
        let mut b = Body::default();
        let (mut at, mut seen) = (addr & !1, HashSet::from([u64::MAX]));
        let mut later = VecDeque::new();
        while b.tokens.len() < limit {
            if !seen.insert(at) {
                let Some(next) = later.pop_front() else { break };
                at = next;
                continue;
            }
            let Some(h) = self.lib.value(at, 2).map(|h| h as u32) else { break };
            let long = h >> 11 >= 0b11101;
            let w = if long { h << 16 | self.lib.value(at + 2, 2).unwrap_or(0) as u32 } else { h };
            let here = at.wrapping_add(4);
            let offset = |v: u32, bits: u32| i64::from((v << (32 - bits)) as i32 >> (32 - bits)) as u64;
            at = at.wrapping_add(if long { 4 } else { 2 });
            // the offset of `b.w`, `bl`, `blx`
            let far = || {
                let s = w >> 26 & 1;
                let i = |k: u32| !(w >> k ^ s) & 1;
                offset(s << 24 | i(13) << 23 | i(11) << 22 | (w >> 16 & 0x3ff) << 12 | (w & 0x7ff) << 1, 25)
            };
            if !long && h >> 11 == 0b11100 || long && w & 0xf800_d000 == 0xf000_9000 {
                at = here.wrapping_add(if long { far() } else { offset((h & 0x7ff) << 1, 12) });
                continue;
            }
            // (register, base, offset, kind) of loads and stores
            let access = match (long, h >> 12) {
                (false, k @ 6..=8) => {
                    let size = [4, 1, 2][k as usize - 6];
                    let load = h >> 11 & 1;
                    Some((h & 7, h >> 3 & 7, (h >> 6 & 31) * size, 2 * size + load))
                }
                (false, 9) => Some((h >> 8 & 7, 13, (h & 0xff) * 4, 8 + (h >> 11 & 1))),
                (true, _) if w >> 25 == 0b111_1100 && w >> 21 & 3 != 3 && (w >> 23 & 1 != 0 || w & 0xd00 == 0xc00) => {
                    let v = if w >> 23 & 1 != 0 {
                        w & 0xfff
                    } else if w & 0x200 != 0 {
                        w & 0xff
                    } else {
                        (w & 0xff).wrapping_neg()
                    };
                    let kind = 2 << (w >> 21 & 3) | w >> 20 & 1 | (w >> 24 & 1) << 8;
                    Some((w >> 12 & 15, w >> 16 & 15, v, kind))
                }
                (true, _) if w >> 25 == 0b111_0100 && w & 0x0160_0000 == 0x0140_0000 => {
                    let v = (w & 0xff) * 4;
                    let v = if w >> 23 & 1 != 0 { v } else { v.wrapping_neg() };
                    Some((w >> 8 & 0xff, w >> 16 & 15, v, 512 | w >> 20 & 1))
                }
                _ => None,
            };
            let test = (w & 0xff) as usize;
            // `cmp`, or `sub` and `clz`
            let first = if long { w & 0xfff0_ff00 == 0xf1b0_0f00 } else { h >> 11 == 0b00101 };
            if (first || long && w & 0xffe0_f000 == 0xf1a0_0000) && own.contains(&test) && !b.tests.contains(&test) {
                b.tests.push(test);
            }
            let mut place = |v: u32| b.frame.push(v ^ 1 << 31);
            let (kind, token) = if long && w & 0xf800_c000 == 0xf000_c000 {
                let to = if w >> 12 & 1 != 0 { here.wrapping_add(far()) } else { u64::MAX };
                (1, if calls { hash(&self.thumb_body(to, 12, &[], false).tokens) as u32 } else { 0 })
            } else if !long && h >> 12 == 13 {
                (2, h >> 8 & 15)
            } else if long && w & 0xf800_d000 == 0xf000_8000 && w >> 23 & 7 != 7 {
                (2, w >> 22 & 15)
            } else if !long && h & 0xf500 == 0xb100 {
                (3, h & 0x807)
            } else if !long && h >> 11 == 0b01001 {
                // a constant next to the code
                (5, h >> 8 & 7)
            } else if long && w & 0xff7f_0000 == 0xf85f_0000 {
                (5, w >> 12 & 15)
            } else if !long && h >> 11 == 0b10100 {
                (6, h >> 8 & 7)
            } else if long && matches!(w & 0xfbff_8000, 0xf20f_0000 | 0xf2af_0000) {
                (6, w >> 8 & 15)
            } else if !long && h >> 11 == 0b00100 && own.contains(&(h as usize & 0xff)) {
                (8, h >> 8 & 7)
            } else if long && w & 0xffff_f000 == 0xf04f_0000 && own.contains(&(w as usize & 0xff)) {
                (8, w >> 8 & 15)
            } else if long
                && w & 0xffe0_f000 == 0xf1a0_0000
                && w >> 16 & 15 != 7
                && own.len() > 1
                && own.contains(&(w as usize & 0xff))
            {
                (13, w & 0x001f_0f00)
            } else if let Some((rt, base, v, kind)) = access {
                if calls && self.frame.contains(&base) {
                    place(v);
                    (9, rt << 16 | base << 12 | kind)
                } else {
                    (10, hash(&(rt, base, v, kind)) as u32)
                }
            } else if calls && !long && h >> 11 == 0b10101 {
                place((h & 0xff) * 4);
                (11, h >> 8 & 7)
            } else if calls && long && w & 0xfb50_8000 == 0xf100_0000 && self.frame.contains(&(w >> 16 & 15)) {
                // add, sub (immediate)
                place(w >> 21 & 7 | (w >> 26 & 1) << 14 | w >> 9 & 0x3800 | (w & 0xff) << 3);
                (12, w & 0x00ff_0f00)
            } else {
                (0, w)
            };
            b.tokens.push(hash(&(kind, token)));
            if calls {
                match (kind, long) {
                    (2, false) => later.push_back(here.wrapping_add(offset((h & 0xff) << 1, 9))),
                    (2, true) => {
                        let (s, j1, j2) = (w >> 26 & 1, w >> 13 & 1, w >> 11 & 1);
                        let v = s << 20 | j2 << 19 | j1 << 18 | (w >> 16 & 0x3f) << 12 | (w & 0x7ff) << 1;
                        later.push_back(here.wrapping_add(offset(v, 21)));
                    }
                    (3, _) => later.push_back(here + u64::from((h >> 9 & 1) << 6 | (h >> 3 & 31) << 1)),
                    _ => {}
                }
            }
            // mov pc, rN; bx; pop {.., pc}; tbb, tbh
            if !long && (h & 0xff87 == 0x4687 || h & 0xff87 == 0x4700 || h >> 8 == 0xbd)
                || long && (w & 0xffff_8000 == 0xe8bd_8000 || w & 0xfff0_ffe0 == 0xe8d0_f000)
            {
                at = u64::MAX;
            }
        }
        b
    }
}

/// Runs of pointers that follow each other in memory.
fn runs(addrs: &[(u64, u64)], step: u64) -> Vec<&[(u64, u64)]> {
    let mut out = Vec::new();
    let mut from = 0;
    for k in 1..=addrs.len() {
        if k == addrs.len() || addrs[k].0 != addrs[k - 1].0.wrapping_add(step) {
            out.push(&addrs[from..k]);
            from = k;
        }
    }
    out
}

/// How much two pieces of code have in common: 0 to 1.
fn alike(a: &[u64], b: &[u64]) -> f64 {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (k, y) in b.iter().enumerate() {
            let above = row[k + 1];
            row[k + 1] = if x == y { diagonal + 1 } else { above.max(row[k]) };
            diagonal = above;
        }
    }
    // compilers also put the two sides of a branch the other way round
    let mut left: HashMap<u64, usize> = HashMap::new();
    b.iter().for_each(|y| *left.entry(*y).or_default() += 1);
    let mut common = 0;
    for x in a {
        if let Some(n) = left.get_mut(x).filter(|n| **n > 0) {
            *n -= 1;
            common += 1;
        }
    }
    let share = |n: usize| 2.0 * n as f64 / (a.len() + b.len()).max(1) as f64;
    share(row[b.len()]).max(share(common) - MOVED)
}

// ----------------------------------------------------------- numbering --

/// From the opcodes of a gadget to those of the stock release.
#[derive(Clone)]
pub struct Numbering {
    /// Stock opcode, and size of the instruction (0: not an opcode).
    to: [(u8, u8); 256],
    /// Opcodes that may have been taken for another of the same shape.
    unsure: BTreeSet<u8>,
    set: Set,
}

/// Opcodes that share their code: address, opcodes.
type Unit = (u64, Vec<usize>);

/// Pair `n` things with `m` others so that they are as alike as possible
/// overall.
fn assign(n: usize, m: usize, score: &impl Fn(usize, usize) -> f64) -> Vec<Option<usize>> {
    let mut all: Vec<(usize, usize)> = (0..n).flat_map(|i| (0..m).map(move |j| (i, j))).collect();
    all.retain(|&(i, j)| score(i, j) >= 0.0);
    all.sort_by(|x, y| score(y.0, y.1).total_cmp(&score(x.0, x.1)));
    let (mut pair, mut taken) = (vec![None; n], vec![false; m]);
    for (i, j) in all {
        if pair[i].is_none() && !taken[j] {
            (pair[i], taken[j]) = (Some(j), true);
        }
    }
    // the best ones first may leave bad ones: exchange while it helps
    for _ in 0..n {
        let mut changed = false;
        for i in 0..n {
            for k in 0..i {
                let (Some(j), Some(l)) = (pair[i], pair[k]) else { continue };
                if score(i, l) >= 0.0
                    && score(k, j) >= 0.0
                    && score(i, l) + score(k, j) > score(i, j) + score(k, l) + 1e-9
                {
                    (pair[i], pair[k], changed) = (Some(l), Some(j), true);
                }
            }
        }
        if !changed {
            break;
        }
    }
    pair
}

/// The group of each of `n` things, given which belong together.
fn groups(n: usize, links: &[(usize, usize)]) -> Vec<usize> {
    let mut group: Vec<usize> = (0..n).collect();
    for &(i, k) in links {
        let (from, to) = (group[i], group[k]);
        group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
    }
    group
}

/// The stock opcode of each of `ops`, which share their code as `names` do,
/// and whether that is certain.
fn same_order(set: &Set, ops: &[usize], body: &Body, names: &[usize], stock: &Body) -> (Vec<usize>, bool) {
    if let [first, second] = *names {
        // (the same thing, and compilers write only the first)
        if (set.info(first).name, set.info(second).name) == ("mod", "math_mod") {
            return (vec![first; 2], true);
        }
    }
    // the code tells them apart by comparing with one after the other
    let left = |all: &[usize], tests: &[usize]| all.iter().copied().filter(|o| !tests.contains(o)).collect::<Vec<_>>();
    let (rest, rest_names) = (left(ops, &body.tests), left(names, &stock.tests));
    if !body.tests.is_empty() && body.tests.len() == stock.tests.len() && rest.len() < 2 {
        let find = |op: &usize| match body.tests.iter().position(|t| t == op) {
            Some(k) => stock.tests[k],
            None => rest_names[0],
        };
        return (ops.iter().map(find).collect(), true);
    }
    // or counts from the first
    let steps = |v: &[usize]| v.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
    (names.to_vec(), steps(ops) == steps(names))
}

impl Numbering {
    /// How many opcodes may have been taken for similar ones.
    pub fn unsure(&self) -> usize {
        self.unsure.len()
    }

    /// Whether the opcodes are those of Frida's own gadgets.
    pub fn is_usual(&self) -> bool {
        self.to.iter().enumerate().all(|(op, t)| t.1 == 0 || t.0 as usize == op)
    }

    fn new(own: &Interpreter, stock: &Interpreter) -> Numbering {
        let set = own.set;
        let mut to = [(0, 0); 256];
        let mut unsure = BTreeSet::new();
        let shapes: BTreeSet<[u8; 4]> = (0..set.len()).map(|k| info_bytes(set.info(k))).collect();
        for shape in shapes {
            let units = |i: &Interpreter| -> Vec<(Unit, Body)> {
                let mut u: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
                for op in (0..set.len()).filter(|&op| i.info[op] == shape && i.used(op)) {
                    u.entry(i.code[op]).or_default().push(op);
                }
                let body = |u: &Unit| {
                    let mut b = i.body(u.0, COMPARED, &u.1, true);
                    if u.1.len() > 1 {
                        b.tests = i.body(u.0, 8 * COMPARED, &u.1, true).tests;
                    }
                    b
                };
                u.into_iter().map(|u| (body(&u), u)).map(|(b, u)| (u, b)).collect()
            };
            let (a, b) = (units(own), units(stock));
            let score: Vec<Vec<f64>> = a
                .iter()
                .map(|(u, x)| {
                    let same = |v: &Unit| v.1.len() == u.1.len();
                    b.iter().map(|(v, y)| if same(v) { alike(&x.tokens, &y.tokens) } else { -1.0 }).collect()
                })
                .collect();
            let score = |i: usize, j: usize| score[i][j];
            let mut pair = assign(a.len(), b.len(), &score);
            // units that could change places: `put_loc2`, `put_loc3`
            let gain = |i: usize, j: usize, k: usize, l: usize| score(i, j) + score(k, l) - score(i, l) - score(k, j);
            let ties: Vec<(usize, usize)> = (0..a.len())
                .flat_map(|i| (0..i).map(move |k| (i, k)))
                .filter(|&(i, k)| matches!((pair[i], pair[k]), (Some(j), Some(l)) if gain(i, j, k, l) < TIE))
                .collect();
            let tied = groups(a.len(), &ties);
            // and those that are much alike: one bad match puts all in doubt
            let likely: Vec<(usize, usize)> = (0..a.len())
                .flat_map(|i| (0..i).map(move |k| (i, k)))
                .filter(|&(i, k)| (0..b.len()).any(|j| score(i, j) >= ALIKE && score(k, j) >= ALIKE))
                .collect();
            let family = groups(a.len(), &likely);
            // two poor matches that could nearly as well change places
            let mut vague = vec![false; a.len()];
            for i in 0..a.len() {
                for k in 0..i {
                    if let (Some(j), Some(l)) = (pair[i], pair[k]) {
                        let swapped = score(i, l).min(score(k, j));
                        if swapped >= 0.0 && gain(i, j, k, l) < CLEAR && score(i, j) + score(k, l) < 2.0 * GOOD {
                            (vague[i], vague[k]) = (true, true);
                        }
                    }
                }
            }

            let mut sure = vec![true; a.len()];
            for g in 0..a.len() {
                let left: Vec<usize> = (0..a.len()).filter(|&i| tied[i] == g && pair[i].is_some()).collect();
                if left.len() < 2 {
                    continue;
                }
                // told by the order of their places in the frame, which the
                // order of the code must confirm
                let mut right: Vec<usize> = left.iter().filter_map(|&i| pair[i]).collect();
                right.sort_unstable();
                let by_place = |u: &[(Unit, Body)], set: &[usize]| {
                    let mut v = set.to_vec();
                    v.sort_by(|&x, &y| (&u[x].1.frame, x).cmp(&(&u[y].1.frame, y)));
                    v
                };
                let (l, r) = (by_place(&a, &left), by_place(&b, &right));
                let plain: BTreeSet<_> = left.iter().zip(&right).collect();
                let confirmed = l.iter().zip(&r).all(|p| plain.contains(&p));
                for (&i, &j) in l.iter().zip(&r) {
                    pair[i] = Some(j);
                    sure[i] = confirmed;
                }
            }
            let good = |i: usize| pair[i].is_some_and(|j| score(i, j) >= ALIKE);
            let doubtful: BTreeSet<usize> = (0..a.len()).filter(|&i| !good(i)).map(|i| family[i]).collect();
            for (i, ((_, ops), body)) in a.iter().enumerate() {
                let Some(j) = pair[i] else {
                    unsure.extend(ops.iter().map(|&op| op as u8));
                    continue;
                };
                let (names, known) = same_order(&set, ops, body, &b[j].0 .1, &b[j].1);
                let sure = sure[i] && known && !vague[i] && !doubtful.contains(&family[i]);
                for (&op, &name) in ops.iter().zip(&names) {
                    to[op] = (name as u8, shape[0]);
                    if !sure {
                        unsure.insert(op as u8);
                    }
                }
            }
        }
        Numbering { to, unsure, set }
    }

    /// Renumber the instructions of a function.  `None`, and nothing is
    /// changed, if they are not code of the gadget.
    pub fn apply(&self, code: &mut [u8]) -> Option<()> {
        let mut starts = Vec::new();
        let mut pc = 0;
        while pc < code.len() {
            let (_, size) = self.to[code[pc] as usize];
            if size == 0 || pc + size as usize > code.len() {
                return None;
            }
            starts.push(pc);
            pc += size as usize;
        }
        for pc in starts {
            code[pc] = self.to[code[pc] as usize].0;
        }
        Some(())
    }
}

// ------------------------------------------------------------- strings --

// addresses no library has
const STRINGS: u64 = 0xa000_0000;
const INPUT: u64 = 0xb000_0000;
const READER: u64 = 0xc000_0000;
const CONTEXT: u64 = 0xc100_0000;
const STACK: u64 = 0xc200_0000;
const STACK_SIZE: usize = 0x4000;
/// Zeros: data of other libraries, and of the thread.
const ZERO: u64 = 0xc300_0000;
const RETURN: u64 = 0xc400_0000;
/// `JSRuntime`: it begins with the functions that manage memory.
const RUNTIME: u64 = 0xc500_0000;
const MALLOC: u64 = 0xc600_0000;
const LONGEST: usize = 0x0800_0000;
/// `sizeof(JSString)` up to the characters.
const HEADER: usize = 16;

/// What interpreted code sees of the world.
trait Memory {
    fn read(&self, addr: u64, buf: &mut [u8]) -> Option<()>;
    fn write(&mut self, addr: u64, data: &[u8]) -> Option<()>;
    /// A call with these arguments: `Some(result)` if it is answered here.
    fn call(&mut self, _: [u64; 3]) -> Option<u64> {
        None
    }
    /// The same for a function of another library, at `addr`.
    fn import(&mut self, _addr: u64, _: [u64; 8]) -> Option<u64> {
        None
    }
    /// The thread pointer.
    fn thread(&self) -> u64 {
        0
    }
}

/// The memory `JS_ReadString` works on.
struct Sandbox<'a> {
    lib: &'a Library<'a>,
    /// The string as the file has it, length included.
    input: &'a [u8],
    /// `BCReaderState`: context, start, position, end, ...
    reader: [u8; 128],
    context: Vec<u8>,
    stack: Vec<u8>,
    /// The string made, once it is asked for.
    string: Vec<u8>,
    chars: u64,
    wide: bool,
}

impl Sandbox<'_> {
    fn area(&self, addr: u64) -> Option<(&[u8], usize)> {
        for (base, d) in [
            (STRINGS, &self.string[..]),
            (INPUT, self.input),
            (READER, &self.reader),
            (CONTEXT, &self.context),
            (STACK, &self.stack),
        ] {
            if addr >= base && addr - base < d.len() as u64 {
                return Some((d, (addr - base) as usize));
            }
        }
        None
    }
}

impl Memory for Sandbox<'_> {
    fn read(&self, addr: u64, buf: &mut [u8]) -> Option<()> {
        if addr < STRINGS {
            return self.lib.read(addr, buf);
        }
        if let Some((d, at)) = self.area(addr) {
            buf.copy_from_slice(d.get(at..at + buf.len())?);
            return Some(());
        }
        if addr == RUNTIME && buf.len() == self.lib.pointer() {
            buf.copy_from_slice(&MALLOC.to_le_bytes()[..buf.len()]);
            return Some(());
        }
        ((RUNTIME..RUNTIME + 0x1000).contains(&addr)
            || (ZERO..ZERO + 0x1000).contains(&addr)
            || self.lib.is_import(addr))
        .then(|| buf.fill(0))
    }

    fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        for (base, d) in [
            (STRINGS, &mut self.string[..]),
            (READER, &mut self.reader),
            (CONTEXT, &mut self.context),
            (STACK, &mut self.stack),
        ] {
            if addr >= base && addr - base < d.len() as u64 {
                let at = (addr - base) as usize;
                d.get_mut(at..at + data.len())?.copy_from_slice(data);
                return Some(());
            }
        }
        None
    }

    fn thread(&self) -> u64 {
        ZERO + 0x800
    }

    fn import(&mut self, addr: u64, [to, b, c, ..]: [u64; 8]) -> Option<u64> {
        if addr == MALLOC {
            // js_malloc(state, size), when the compiler has put the function
            // that makes strings into the one that reads them
            let needed = HEADER + ((self.chars as usize) << u32::from(self.wide));
            if !self.string.is_empty() || !(needed..needed + 16).contains(&(b as usize)) {
                return None;
            }
            self.string = vec![0; b as usize];
            return Some(STRINGS);
        }
        let (from, value, size) = match self.lib.import(addr)? {
            b"memcpy" | b"memmove" | b"__aeabi_memcpy" | b"__aeabi_memcpy4" | b"__aeabi_memcpy8"
            | b"__aeabi_memmove" | b"__aeabi_memmove4" | b"__aeabi_memmove8" | b"__memcpy_chk" | b"__memmove_chk" => {
                (Some(b), 0, c)
            }
            b"memset" | b"__memset_chk" => (None, b as u8, c),
            b"__aeabi_memset" | b"__aeabi_memset4" | b"__aeabi_memset8" => (None, c as u8, b),
            b"__aeabi_memclr" | b"__aeabi_memclr4" | b"__aeabi_memclr8" => (None, 0, b),
            _ => return None,
        };
        // (nothing here is larger than the string)
        if size > (self.input.len() + STACK_SIZE) as u64 * 2 {
            return None;
        }
        let mut data = vec![value; size as usize];
        if size > 0 {
            if let Some(from) = from {
                self.read(from, &mut data)?;
            }
            self.write(to, &data)?;
        }
        Some(to)
    }

    fn call(&mut self, x: [u64; 3]) -> Option<u64> {
        let bytes = self.chars << u32::from(self.wide);
        // js_alloc_string(ctx, length, is_wide)
        if self.string.is_empty() && x[1] as u32 as u64 == self.chars && x[2] as u32 == u32::from(self.wide) {
            self.string = vec![0; HEADER + bytes as usize + 2];
            self.string[0] = 1;
            let word = self.chars as u32 | u32::from(self.wide) << 31;
            self.string[4..8].copy_from_slice(&word.to_le_bytes());
            return Some(STRINGS);
        }
        // memcpy(string, input, size).  Not every call with these registers is
        // one: the end of the function may be a call too
        let to = STRINGS + HEADER as u64;
        if x[0] != to || x[2] != bytes || self.string.len() < HEADER + bytes as usize {
            return None;
        }
        let from = x[1].checked_sub(INPUT).filter(|f| *f <= (self.input.len() as u64).saturating_sub(bytes))? as usize;
        let n = bytes as usize;
        self.string[HEADER..HEADER + n].copy_from_slice(&self.input[from..from + n]);
        Some(x[0])
    }
}

/// Run `function` as `JS_ReadString` on `input`: a length and the characters
/// after it.  Returns the characters.
fn read_string(lib: &Library, function: u64, input: &[u8], chars: usize, wide: bool) -> Option<Vec<u8>> {
    if input.len() > LONGEST {
        return None;
    }
    let p = lib.pointer();
    let mut reader = [0; 128];
    for (k, v) in [CONTEXT, INPUT, INPUT, INPUT + input.len() as u64].iter().enumerate() {
        reader[k * p..k * p + p].copy_from_slice(&v.to_le_bytes()[..p]);
    }
    let mut mem = Sandbox {
        lib,
        input,
        reader,
        // (whichever of them is `rt`)
        context: RUNTIME.to_le_bytes()[..p].repeat(0x400 / p),
        stack: vec![0; STACK_SIZE],
        string: Vec::new(),
        chars: chars as u64,
        wide,
    };
    let (stack, limit) = (STACK + STACK_SIZE as u64 - 0x100, 50_000 + 500 * input.len());
    let result = if lib.arm32 {
        let mut cpu = a32::Cpu::new();
        (cpu.r[0], cpu.r[13]) = (READER as u32, stack as u32);
        cpu.run(&mut mem, function as u32, RETURN as u32, limit)?;
        u64::from(cpu.r[0])
    } else {
        let mut cpu = a64::Cpu::new();
        (cpu.x[0], cpu.x[31]) = (READER, stack);
        cpu.run(&mut mem, function, RETURN, limit)?;
        cpu.x[0]
    };
    // the whole input is read
    if result != STRINGS || mem.reader[2 * p..3 * p] != (INPUT + input.len() as u64).to_le_bytes()[..p] {
        return None;
    }
    Some(mem.string.get(HEADER..HEADER + (chars << usize::from(wide)))?.to_vec())
}

// -------------------------------------------------------------- scripts --

const LIMIT: u64 = 1 << 28;
const DEPTH: usize = 200;

/// Walks the byte code of a script (the format of QuickJS 2024) and rewrites
/// it in place: no size changes.
struct Rewriter<'a> {
    gadget: &'a Gadget<'a>,
    data: Vec<u8>,
    pos: usize,
    numbers: &'a Numbering,
    function: Option<u64>,
    /// Opcodes of the gadget the script uses.
    used: BTreeSet<u8>,
}

type Step = Result<(), String>;

impl Rewriter<'_> {
    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what} at offset {}", self.pos))
    }

    fn u8(&mut self) -> Result<u8, String> {
        let Some(&b) = self.data.get(self.pos) else { return self.err("end of file") };
        self.pos += 1;
        Ok(b)
    }

    fn leb(&mut self) -> Result<usize, String> {
        let mut v = 0u64;
        for k in 0..5 {
            let b = self.u8()?;
            v |= u64::from(b & 0x7f) << (7 * k);
            if b < 0x80 {
                return if v <= 2 * LIMIT { Ok(v as usize) } else { self.err("number too large") };
            }
        }
        self.err("bad number")
    }

    /// A number of any size.
    fn skip_leb(&mut self) -> Step {
        for _ in 0..10 {
            if self.u8()? < 0x80 {
                return Ok(());
            }
        }
        self.err("bad number")
    }

    fn skip(&mut self, n: usize) -> Step {
        if n > self.data.len() - self.pos {
            return self.err("end of file");
        }
        self.pos += n;
        Ok(())
    }

    fn string(&mut self) -> Step {
        let start = self.pos;
        let v = self.leb()?;
        let (chars, wide) = (v >> 1, v & 1 != 0);
        let from = self.pos;
        self.skip(chars << usize::from(wide))?;
        if let (Some(f), true) = (self.function, chars > 0) {
            let Some(text) = read_string(&self.gadget.lib, f, &self.data[start..self.pos], chars, wide) else {
                return self.err("the gadget does not read the string that ends");
            };
            self.data[from..self.pos].copy_from_slice(&text);
        }
        Ok(())
    }

    fn function(&mut self, depth: usize) -> Step {
        let flags = u16::from(self.u8()?) | u16::from(self.u8()?) << 8;
        self.u8()?; // js_mode
        for _ in 0..5 {
            self.skip_leb()?; // name, arguments, variables, declared arguments, stack
        }
        let (closures, constants, code, locals) = (self.leb()?, self.leb()?, self.leb()?, self.leb()?);
        for _ in 0..locals {
            for _ in 0..3 {
                self.skip_leb()?; // name, scope, next in scope
            }
            self.u8()?;
        }
        for _ in 0..closures {
            self.skip_leb()?; // name
            self.skip_leb()?; // index
            self.u8()?;
        }
        let from = self.pos;
        self.skip(code)?;
        let body = &mut self.data[from..from + code];
        let before = body.to_vec();
        if self.numbers.apply(body).is_none() {
            return self.err("not code of this gadget in the function that ends");
        }
        let mut pc = 0;
        while pc < code {
            self.used.insert(before[pc]);
            pc += self.numbers.to[before[pc] as usize].1 as usize;
        }
        // has_debug
        if flags & 1 << 10 != 0 {
            self.skip_leb()?; // file
            self.skip_leb()?; // line
            let n = self.leb()?;
            self.skip(n)?;
        }
        for _ in 0..constants {
            self.value(depth + 1)?;
        }
        Ok(())
    }

    fn module(&mut self, depth: usize) -> Step {
        self.skip_leb()?; // name
        for _ in 0..self.leb()? {
            self.skip_leb()?; // required module
        }
        for _ in 0..self.leb()? {
            // export: kind, variable, local name, name
            let local = self.u8()? != 0;
            for _ in 0..2 + usize::from(local) {
                self.skip_leb()?;
            }
        }
        for _ in 0..self.leb()? {
            self.skip_leb()?; // export *
        }
        for _ in 0..self.leb()? {
            for _ in 0..3 {
                self.skip_leb()?; // import: variable, name, module
            }
        }
        self.u8()?; // top level await
        self.value(depth + 1)
    }

    fn value(&mut self, depth: usize) -> Step {
        if depth > DEPTH {
            return self.err("nested too deeply");
        }
        match self.u8()? {
            1..=4 => Ok(()),
            5 => self.skip_leb(),
            6 => self.skip(8),
            7 => self.string(),
            // object, array, template
            8 => {
                for _ in 0..self.leb()? {
                    self.skip_leb()?;
                    self.value(depth + 1)?;
                }
                Ok(())
            }
            9 => {
                for _ in 0..self.leb()? {
                    self.value(depth + 1)?;
                }
                Ok(())
            }
            // big numbers: exponent and sign (small ones have no digits)
            10..=12 => {
                let from = self.pos;
                self.skip_leb()?;
                let e = self.data[from..self.pos].iter().rev().fold(0u64, |v, b| v << 7 | u64::from(b & 0x7f)) as u32;
                let e = (e >> 1) as i32 ^ -((e & 1) as i32);
                if (0..=2).contains(&(e >> 1)) {
                    return Ok(());
                }
                let n = self.leb()?;
                self.skip(n)
            }
            13 => {
                for _ in 0..=self.leb()? {
                    self.value(depth + 1)?;
                }
                Ok(())
            }
            14 => self.function(depth),
            15 => self.module(depth),
            // typed array: kind, length, offset, buffer
            16 => {
                self.u8()?;
                self.skip_leb()?;
                self.skip_leb()?;
                self.value(depth + 1)
            }
            17 => {
                let n = self.leb()?;
                self.skip(n)
            }
            // date, object of a primitive value
            19 | 20 => self.value(depth + 1),
            _ => {
                self.pos -= 1;
                self.err("a kind of value not supported here")
            }
        }
    }

    fn script(&mut self) -> Step {
        if !matches!(self.u8()?, 1 | 2) {
            self.pos = 0;
            return self.err("not byte code of Frida 16.2 to 17.23");
        }
        // one after the other, for modules
        loop {
            for _ in 0..self.leb()? {
                self.string()?;
            }
            self.value(0)?;
            if !matches!(self.data.get(self.pos), Some(1 | 2)) {
                return Ok(());
            }
            self.pos += 1;
        }
    }
}

/// A script as the unmodified release would have it.
pub struct Script {
    pub data: Vec<u8>,
    /// Its strings were encrypted.
    pub decrypted: bool,
    /// Instructions it uses that may be wrong.
    pub unsure: Vec<&'static str>,
}

/// A gadget library.
pub struct Gadget<'a> {
    lib: Library<'a>,
    readers: OnceCell<Vec<u64>>,
}

impl<'a> Gadget<'a> {
    /// `None` if `data` is not an ARM library.
    pub fn new(data: &'a [u8]) -> Option<Gadget<'a>> {
        Some(Gadget { lib: Library::new(data)?, readers: OnceCell::new() })
    }

    /// The releases of Frida it may be made from, and the system and
    /// processor it is for: the stock gadgets to compare it with.
    pub fn releases(&self) -> (Vec<String>, &'static str) {
        let Some((set, _)) = Interpreter::find_info(&self.lib) else { return (Vec::new(), self.lib.target()) };
        let fits = |v: &[u32; 3]| (set.since..=set.until).contains(v);
        let mut own: Vec<[u32; 3]> = self.lib.releases().into_iter().filter(fits).collect();
        own.sort_unstable();
        own.dedup();
        // (other numbers look like one: the last is the likeliest)
        let names = match own.last() {
            Some([a, b, c]) => vec![format!("{a}.{b}.{c}")],
            None => set.usual.iter().map(|r| r.to_string()).collect(),
        };
        (names, self.lib.target())
    }

    /// Whether it is for 32-bit ARM (else ARM64).
    pub fn is_32_bit(&self) -> bool {
        self.lib.arm32
    }

    /// The usual numbering, if the gadget describes its opcodes in the usual
    /// order.  No stock gadget is needed then.
    pub fn stock_numbering(&self) -> Option<Numbering> {
        let (set, own) = Interpreter::find_info(&self.lib)?;
        let mut to = [(0, 0); 256];
        for (op, i) in own.iter().enumerate() {
            if *i != info_bytes(set.info(op)) {
                return None;
            }
            to[op] = (op as u8, i[0]);
        }
        Some(Numbering { to, unsure: BTreeSet::new(), set })
    }

    /// Compare the interpreter with that of the stock gadget.
    pub fn numbering(&self, stock: &Gadget) -> Result<Numbering, String> {
        let own = Interpreter::new(&self.lib).ok_or("no QuickJS of Frida found in the gadget")?;
        let stock = Interpreter::new(&stock.lib).ok_or("no QuickJS found in the stock gadget")?;
        if own.set.since != stock.set.since {
            return Err("the original gadget is of another release".into());
        }
        let n = Numbering::new(&own, &stock);
        let total = n.to.iter().filter(|t| t.1 != 0).count();
        if total < 200 || n.unsure.len() * 3 > total {
            return Err("its interpreter is too different from the original's to tell the opcodes".into());
        }
        Ok(n)
    }

    /// Every function that is called somewhere: one of them reads strings.
    fn functions(&self) -> &[u64] {
        self.readers.get_or_init(|| {
            let mut out = BTreeSet::new();
            for s in self.lib.segments.iter().filter(|s| s.code) {
                let (d, addr) = self.lib.contents(s);
                if self.lib.arm32 {
                    for (k, w) in d.chunks_exact(4).enumerate() {
                        let w = u32::from_le_bytes(w.try_into().unwrap());
                        // bl of ARM code, blx to Thumb
                        let delta = ((w << 8) as i32 >> 6) as u32;
                        let to = (addr as u32).wrapping_add(4 * k as u32 + 8).wrapping_add(delta);
                        match w >> 24 {
                            0xeb => out.insert(u64::from(to)),
                            0xfa | 0xfb => out.insert(u64::from(to | w >> 23 & 2 | 1)),
                            _ => false,
                        };
                    }
                    let half = |k: usize| d.get(2 * k..2 * k + 2).map(|h| u32::from(h[0]) | u32::from(h[1]) << 8);
                    for k in 0..d.len() / 2 {
                        let (Some(a), Some(b)) = (half(k), half(k + 1)) else { break };
                        // bl, blx
                        if a >> 11 == 0b11110 && b & 0xc000 == 0xc000 {
                            let s = a >> 10 & 1;
                            let i = |j: u32| !(b >> j ^ s) & 1;
                            let v = s << 24 | i(13) << 23 | i(11) << 22 | (a & 0x3ff) << 12 | (b & 0x7ff) << 1;
                            let to = (addr as u32)
                                .wrapping_add(2 * k as u32 + 4)
                                .wrapping_add(((v << 7) as i32 >> 7) as u32);
                            out.insert(u64::from(if b >> 12 & 1 != 0 { to | 1 } else { to & !3 }));
                        }
                    }
                    continue;
                }
                for (k, w) in d.chunks_exact(4).enumerate() {
                    let w = u32::from_le_bytes(w.try_into().unwrap());
                    if w >> 26 == 0x25 {
                        let delta = (((w << 6) as i32 >> 4) as i64) as u64;
                        out.insert(addr.wrapping_add(4 * k as u64).wrapping_add(delta));
                    }
                }
            }
            out.into_iter().collect()
        })
    }

    /// Read a script as the gadget does, whatever it has done to the format:
    /// the memory that holds it then.
    pub fn load(&self, script: &[u8]) -> Result<Image, String> {
        load::load(self, script)
    }

    /// Rewrite a script made for this gadget.
    pub fn rewrite(&self, script: &[u8], numbers: &Numbering) -> Result<Script, String> {
        if numbers.set.since != CURRENT.since {
            return Err("only the format of Frida 16.2 to 17.23 can be rewritten".into());
        }
        let mut r =
            Rewriter { gadget: self, data: script.to_vec(), pos: 0, numbers, function: None, used: BTreeSet::new() };
        // the first strings, to try the functions on
        r.u8()?;
        let count = r.leb()?;
        let mut samples = Vec::new();
        for _ in 0..count.min(16) {
            let start = r.pos;
            let v = r.leb()?;
            r.skip((v >> 1) << (v & 1))?;
            if v >> 1 > 0 {
                samples.push((&script[start..r.pos], v >> 1, v & 1 != 0));
            }
        }
        samples.sort_by_key(|s| s.1);
        let reads = |f: &u64| samples.iter().all(|&(s, n, wide)| read_string(&self.lib, *f, s, n, wide).is_some());
        r.function = if samples.is_empty() { None } else { self.functions().iter().copied().find(reads) };
        if r.function.is_none() && !samples.is_empty() {
            return Err("the function of the gadget that reads strings was not found".into());
        }
        r.pos = 0;
        r.script()?;
        let unsure = r
            .used
            .intersection(&numbers.unsure)
            .map(|&op| numbers.set.info(numbers.to[op as usize].0 as usize).name)
            .collect();
        // (strings and code are rewritten in place: compare the first ones)
        let decrypted = samples.iter().any(|(s, ..)| {
            let at = s.as_ptr() as usize - script.as_ptr() as usize;
            r.data[at..at + s.len()] != **s
        });
        Ok(Script { data: r.data, decrypted, unsure })
    }
}

#[cfg(test)]
mod tests;
