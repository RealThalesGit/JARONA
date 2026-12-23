//! Gadgets made up here: an ELF file with the tables of QuickJS, an
//! "interpreter" of a few instructions per opcode, and a string reader.

use super::*;

const OPCODES: usize = CURRENT.ops.len() - CURRENT.temps;

fn info(op: usize) -> &'static OpInfo {
    CURRENT.info(op)
}

/// `JS_ReadString` that decrypts: every byte is combined with a key that
/// depends on the length and on what is left.
const READ_STRING: [u32; 35] = [
    0xa9bd_7bfd,
    0xa901_53f3,
    0xaa00_03f3,
    0xf940_0a69,
    0x5280_0014,
    0x5280_000b,
    0x3840_152a,
    0x1200_194c,
    0x1acb_218c,
    0x2a0c_0294,
    0x1100_1d6b,
    0x373f_ff6a,
    0xf900_0a69,
    0x1200_0282,
    0x5301_7e81,
    0xf940_0260,
    0x9400_0012,
    0x5301_7e8b,
    0x1200_0282,
    0x1ac2_216c,
    0xf940_0a69,
    0x9100_400d,
    0x3400_010c,
    0x3840_152a,
    0x4a0b_014a,
    0x5219_014a,
    0x3800_15aa,
    0x1b0b_316b,
    0x7100_058c,
    0x54ff_ff41,
    0xf900_0a69,
    0xa941_53f3,
    0xa8c3_7bfd,
    0xd65f_03c0,
    0xd65f_03c0,
];
/// The usual one: `memcpy`, then the end of the function, which compilers
/// share between functions: a call with the registers of the copy still set.
const COPY_STRING: [u32; 35] = [
    0xa9bd_7bfd,
    0xa901_53f3,
    0xf900_13f5,
    0xaa00_03f3,
    0xf940_0a69,
    0x5280_0014,
    0x5280_000b,
    0x3840_152a,
    0x1200_194c,
    0x1acb_218c,
    0x2a0c_0294,
    0x1100_1d6b,
    0x373f_ff6a,
    0xf900_0a69,
    0x1200_0282,
    0x5301_7e81,
    0xf940_0260,
    0x9400_0011,
    0xaa00_03f5,
    0x5301_7e8b,
    0x1200_0282,
    0x1ac2_2162,
    0xf940_0a61,
    0x8b02_0029,
    0xf900_0a69,
    0x9100_42a0,
    0x9400_0008,
    0xaa15_03e0,
    0x9400_0003,
    0xa8c3_7bfd,
    0xd65f_03c0,
    0xa941_53f3,
    0xf940_13f5,
    0xd65f_03c0,
    0xd65f_03c0,
];
/// The same two for Thumb.
const READ_STRING_32: [u16; 41] = [
    0xb5b0, 0x4604, 0x68a1, 0x2500, 0x2200, 0xf811, 0x3b01, 0xf003, 0x007f, 0x4090, 0x4305, 0x3207, 0x0618, 0xd4f6,
    0x60a1, 0xf005, 0x0201, 0x0869, 0x6820, 0xf000, 0xf813, 0xf005, 0x0201, 0x086b, 0x4093, 0x68a1, 0xf100, 0x0210,
    0xb143, 0xf811, 0x5b01, 0x405d, 0xf085, 0x0580, 0xf802, 0x5b01, 0x3b01, 0xe7f5, 0x60a1, 0xbdb0, 0x4770,
];
const COPY_STRING_32: [u16; 36] = [
    0xb570, 0x4604, 0x68a1, 0x2500, 0x2200, 0xf811, 0x3b01, 0xf003, 0x007f, 0x4090, 0x4305, 0x3207, 0x0618, 0xd4f6,
    0x60a1, 0xf005, 0x0201, 0x0869, 0x6820, 0xf000, 0xf80e, 0x4606, 0xf005, 0x0301, 0x086a, 0x409a, 0x68a1, 0x188b,
    0x60a3, 0xf106, 0x0010, 0xf000, 0xf802, 0x4630, 0xbd70, 0x4770,
];
const RET: u32 = 0xd65f_03c0;

const INFO: usize = 0x1000;
const JUMPS: usize = 0x2000;
const RELOCATIONS: usize = 0x3000;
const CODE: usize = 0x5000;

/// `order[k]`: what opcode `k` of the gadget is in the stock release.
fn library(order: &[usize], decrypts: bool) -> Vec<u8> {
    library_of(&CURRENT, order, decrypts)
}

fn library_of(set: &Set, order: &[usize], decrypts: bool) -> Vec<u8> {
    let mut d = vec![0u8; CODE];
    let put = |d: &mut Vec<u8>, at: usize, b: &[u8]| {
        if d.len() < at + b.len() {
            d.resize(at + b.len(), 0);
        }
        d[at..at + b.len()].copy_from_slice(b);
    };
    put(&mut d, 0, b"\x7fELF\x02\x01\x01");
    put(&mut d, 16, &[3, 0, 183, 0]);
    put(&mut d, 32, &64u64.to_le_bytes());
    put(&mut d, 56, &[2, 0]);
    put(&mut d, 0x200, format!("\0{}\0\x01\0\0\0Android\0", set.usual[0]).as_bytes());
    let dynamic = [7, RELOCATIONS as u64, 8, 256 * 24, 0, 0];
    dynamic.iter().enumerate().for_each(|(k, v)| put(&mut d, 0x300 + 8 * k, &v.to_le_bytes()));

    // the frame, then the code of the opcodes in the order of the source
    let mut words = vec![0x9101_03f3]; // add x19, sp, #0x40
    let mut code = [0; 256];
    let unused = CODE as u64 + 4;
    words.extend([0xd280_0000, RET]);
    for (stock, at) in code.iter_mut().enumerate().take(set.len()) {
        if set.info(stock).name == "math_mod" {
            continue;
        }
        *at = (CODE + 4 * words.len()) as u64;
        let own = order.iter().position(|&s| s == stock).unwrap() as u32;
        let shape = set.info(stock);
        if matches!(shape.name, "put_loc0" | "put_loc1" | "put_loc2" | "put_loc3") {
            // told apart by the place in the frame only
            words.push(0xf900_0268 | (stock as u32 & 31) << 10); // str x8, [x19, #..]
            words.extend([0xaa09_03e8, 0xaa0a_03e9]);
        } else {
            words.extend((1..5).map(|k| 0x9100_0108 | (stock as u32 * k + k) << 10));
            // add x8, x8, #..
        }
        words.extend([0x5280_0002 | own << 5, 0xd61f_0120]); // mov w2, #own; br x9
    }
    // (the oldest have no `math_mod`)
    let position = |name: &str| (0..set.len()).find(|&k| set.info(k).name == name);
    if let (Some(k), Some(same)) = (position("math_mod"), position("mod")) {
        code[k] = code[same];
    }
    let reader = CODE + 4 * words.len();
    if decrypts {
        words.extend(READ_STRING);
    } else {
        words.extend(COPY_STRING);
    }
    let delta = (reader as i64 - (CODE + 4 * words.len()) as i64) / 4;
    words.push(0x9400_0000 | delta as u32 & 0x3ff_ffff); // bl
    words.iter().enumerate().for_each(|(k, w)| put(&mut d, CODE + 4 * k, &w.to_le_bytes()));

    for k in 0..256 {
        let to = order.get(k).map_or(unused, |&s| code[s]);
        let r = [(JUMPS + 8 * k) as u64, 0x403, to];
        r.iter().enumerate().for_each(|(n, v)| put(&mut d, RELOCATIONS + 24 * k + 8 * n, &v.to_le_bytes()));
    }
    put_info(&mut d, set, order);
    let size = d.len() as u64;
    for (n, (kind, at, size)) in [(1u32, 0u64, size), (2, 0x300, 48)].into_iter().enumerate() {
        let h = 64 + 56 * n;
        put(&mut d, h, &kind.to_le_bytes());
        put(&mut d, h + 4, &5u32.to_le_bytes());
        [(8, at), (16, at), (32, size), (40, size)].iter().for_each(|(o, v)| put(&mut d, h + o, &v.to_le_bytes()));
    }
    d
}

/// The same as a 32-bit ARM library.
fn library_32(order: &[usize], decrypts: bool) -> Vec<u8> {
    let mut d = vec![0u8; CODE];
    let put = |d: &mut Vec<u8>, at: usize, b: &[u8]| {
        if d.len() < at + b.len() {
            d.resize(at + b.len(), 0);
        }
        d[at..at + b.len()].copy_from_slice(b);
    };
    put(&mut d, 0, b"\x7fELF\x01\x01\x01");
    put(&mut d, 16, &[3, 0, 40, 0]);
    put(&mut d, 28, &64u32.to_le_bytes());
    put(&mut d, 44, &[2, 0]);
    put(&mut d, 0x200, b"\x0017.2.10\0\x01\0\0\0Android\0");
    let dynamic = [17, RELOCATIONS as u32, 18, 256 * 8, 0, 0];
    dynamic.iter().enumerate().for_each(|(k, v)| put(&mut d, 0x300 + 4 * k, &v.to_le_bytes()));

    let mut code_words: Vec<u16> = vec![0xaf10, 0x2000, 0x4770]; // add r7, sp, #0x40; movs r0, #0; bx lr
    let mut code = [0; 256];
    let unused = CODE + 2;
    for (stock, at) in code.iter_mut().enumerate().take(OPCODES) {
        let shape = info(stock);
        if shape.name == "math_mod" {
            continue;
        }
        *at = CODE + 2 * code_words.len();
        let own = order.iter().position(|&s| s == stock).unwrap() as u16;
        if matches!(shape.name, "put_loc0" | "put_loc1" | "put_loc2" | "put_loc3") {
            code_words.push(0x6038 | (stock as u16 & 31) << 6); // str r0, [r7, #..]
            code_words.extend([0x4610, 0x4619]);
        } else {
            for k in 1..5 {
                let v = stock as u16 * k + k; // addw r0, r0, #..
                code_words.extend([0xf200 | v >> 11 << 10, (v >> 8 & 7) << 12 | v & 0xff]);
            }
        }
        code_words.extend([0x2200 | own, 0x468f]); // movs r2, #own; mov pc, r1
    }
    let position = |name: &str| (0..OPCODES).find(|&k| info(k).name == name).unwrap();
    code[position("math_mod")] = code[position("mod")];
    let reader = code_words.len();
    code_words.extend(if decrypts { &READ_STRING_32[..] } else { &COPY_STRING_32[..] });
    let back = 2 * (reader as i32 - code_words.len() as i32) - 4;
    code_words.extend([0xf7ff, 0xf800 | (back >> 1) as u16 & 0x7ff]); // bl
    code_words.iter().enumerate().for_each(|(k, w)| put(&mut d, CODE + 2 * k, &w.to_le_bytes()));

    for k in 0..256 {
        let to = order.get(k).map_or(unused, |&s| code[s]) as u32;
        put(&mut d, JUMPS + 4 * k, &to.to_le_bytes());
        put(&mut d, RELOCATIONS + 8 * k, &((JUMPS + 4 * k) as u32).to_le_bytes());
        put(&mut d, RELOCATIONS + 8 * k + 4, &23u32.to_le_bytes());
    }
    put_info(&mut d, &CURRENT, order);
    let size = d.len() as u32;
    for (n, (kind, at, size)) in [(1u32, 0u32, size), (2, 0x300, 24)].into_iter().enumerate() {
        let header = [kind, at, at, at, size, size, 5];
        header.iter().enumerate().for_each(|(k, v)| put(&mut d, 64 + 32 * n + 4 * k, &v.to_le_bytes()));
    }
    d
}

fn put_info(d: &mut [u8], set: &Set, order: &[usize]) {
    for k in 0..set.ops.len() {
        let i = match k {
            k if k < set.temp => set.info(order[k]),
            k if k < set.temp + set.temps => &set.ops[k],
            k => set.info(order[k - set.temps]),
        };
        d[INFO + 4 * k..][..4].copy_from_slice(&info_bytes(i));
    }
}

/// Makes a library: the numbering, and whether strings are encrypted.
type Maker = fn(&[usize], bool) -> Vec<u8>;
const BOTH: [(Maker, &str); 2] = [(library, "android-arm64"), (library_32, "android-arm")];

fn random(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 8) as usize
}

fn shuffled(seed: u64) -> Vec<usize> {
    shuffled_of(OPCODES, seed)
}

fn shuffled_of(count: usize, mut seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    for k in (1..count).rev() {
        order.swap(k, random(&mut seed) % (k + 1));
    }
    order
}

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "bin"))
        .map(|p| (p.display().to_string(), std::fs::read(&p).unwrap()))
        .filter(|(_, d)| matches!(d[0], 1 | 2))
        .collect();
    v.sort();
    assert!(v.len() > 20);
    v
}

#[test]
fn renumbered_and_encrypted() {
    BOTH.iter().for_each(|(library, target)| check_renumbered(*library, target));
}

fn check_renumbered(library: Maker, target: &'static str) {
    let order = shuffled(0x1234_5678_9abc);
    let (own, stock) = (library(&order, true), library(&(0..OPCODES).collect::<Vec<_>>(), false));
    let (own, stock) = (Gadget::new(&own).unwrap(), Gadget::new(&stock).unwrap());
    assert_eq!(own.releases(), (vec!["17.2.10".to_string()], target));
    assert!(own.stock_numbering().is_none());
    let numbers = own.numbering(&stock).unwrap();
    assert!(numbers.unsure.is_empty(), "{:?}", numbers.unsure);
    for (k, &s) in order.iter().enumerate() {
        let name = if info(s).name == "math_mod" { "mod" } else { info(s).name };
        if info(s).size != 0 {
            assert_eq!(info(numbers.to[k].0 as usize).name, name);
        }
    }

    // the way back, to make scripts for the gadget
    let mut back = Numbering { to: [(0, 0); 256], unsure: BTreeSet::new(), set: CURRENT };
    for (k, &s) in order.iter().enumerate() {
        back.to[s] = (k as u8, info(s).size);
    }
    for (name, script) in fixtures() {
        let made = own.rewrite(&script, &back).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(made.data != script);
        let read = own.rewrite(&made.data, &numbers).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(read.data == script && read.decrypted && read.unsure.is_empty(), "{name}");
        // the wrong gadget says so, or at least makes nothing up
        assert!(stock.rewrite(&made.data, &stock.stock_numbering().unwrap()).map_or(true, |s| !s.decrypted));
    }
}

#[test]
fn sets_are_the_numbering_of_finished_code() {
    use crate::bytecode::opcodes::Dialect;
    let dialects = [Dialect::Vanilla, Dialect::OldVanilla, Dialect::V2026, Dialect::V2020_09];
    for (set, dialect) in SETS.iter().zip(dialects) {
        for op in 0..set.len() {
            assert_eq!((op, set.info(op).name), (op, dialect.info(op as u8).name), "{}", set.usual[0]);
        }
    }
}

#[test]
fn renumbered_of_any_release() {
    for set in &SETS {
        let order = shuffled_of(set.len(), 0x9876_5432);
        let plain: Vec<usize> = (0..set.len()).collect();
        let (own, stock) = (library_of(set, &order, false), library_of(set, &plain, false));
        let (own, stock) = (Gadget::new(&own).unwrap(), Gadget::new(&stock).unwrap());
        assert_eq!(own.releases().0, [set.usual[0]]);
        assert!(own.stock_numbering().is_none() && stock.stock_numbering().unwrap().is_usual());
        let numbers = own.numbering(&stock).unwrap();
        assert!(numbers.unsure.is_empty(), "{}: {:?}", set.usual[0], numbers.unsure);
        for (k, &s) in order.iter().enumerate().filter(|(_, s)| set.info(**s).size != 0) {
            let name = if set.info(s).name == "math_mod" { "mod" } else { set.info(s).name };
            assert_eq!(set.info(numbers.to[k].0 as usize).name, name);
        }
        // only one format can be rewritten; the others are for the loader
        if set.since != CURRENT.since {
            assert!(own.rewrite(&fixtures()[0].1, &numbers).is_err());
            let other = library(&(0..OPCODES).collect::<Vec<_>>(), false);
            let other = Gadget::new(&other).unwrap();
            assert!(own.numbering(&other).is_err());
        }
    }
}

#[test]
fn stock_gadget_changes_nothing() {
    for (library, _) in BOTH {
        let stock = library(&(0..OPCODES).collect::<Vec<_>>(), false);
        let stock = Gadget::new(&stock).unwrap();
        let numbers = stock.stock_numbering().unwrap();
        for (name, script) in fixtures() {
            let read = stock.rewrite(&script, &numbers).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(read.data == script && !read.decrypted, "{name}");
        }
    }
}

#[test]
fn damaged_input() {
    BOTH.iter().for_each(|(library, _)| check_damaged(*library));
}

fn check_damaged(library: Maker) {
    let order = shuffled(99);
    let good = library(&order, true);
    let stock = library(&(0..OPCODES).collect::<Vec<_>>(), false);
    let stock = Gadget::new(&stock).unwrap();
    let numbers = Gadget::new(&good).unwrap().numbering(&stock).unwrap();
    let script = fixtures().swap_remove(3).1;
    let mut seed = 7;
    for n in 0..150 {
        let (mut lib, mut s) = (good.clone(), script.clone());
        for _ in 0..1 + n % 4 {
            // the headers, the tables, the string reader; and the script
            let from = [0, 0x300, INFO, RELOCATIONS, lib.len() - 160][random(&mut seed) % 5];
            let at = from + random(&mut seed) % 160;
            lib[at] = random(&mut seed) as u8;
            let at = random(&mut seed) % s.len();
            s[at] = random(&mut seed) as u8;
        }
        if n % 10 == 0 {
            lib.truncate(random(&mut seed) % lib.len());
        }
        let Some(g) = Gadget::new(&lib) else { continue };
        let _ = (g.releases(), g.numbering(&stock).is_ok(), g.rewrite(&s, &numbers).is_ok());
        if n % 5 == 0 {
            assert!(g.load(&s).is_err());
        }
    }
}

/// The gadget's own loader against the usual reader, on official gadgets and
/// scripts made for them.
#[test]
#[ignore = "needs JARONA_GADGET (a library) and JARONA_SCRIPTS (a directory)"]
fn loads_like_the_usual_reader() {
    use crate::{bytecode, decompiler};
    let var = |name| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let library = std::fs::read(var("JARONA_GADGET")).unwrap();
    let gadget = Gadget::new(&library).unwrap();
    let (mut same, mut bad) = (0, Vec::new());
    for e in std::fs::read_dir(var("JARONA_SCRIPTS")).unwrap() {
        let path = e.unwrap().path();
        let Ok(script) = std::fs::read(&path) else { continue };
        let Ok(mut program) = bytecode::value::parse_program(&script, None) else { continue };
        // (made for another release: not this gadget's)
        let Ok(image) = gadget.load(&script) else { continue };
        let mut scan = bytecode::heap::recover(&image);
        let lines = |js: String| {
            js.lines().filter(|l| !l.is_empty() && !l.starts_with("/* =====")).map(String::from).collect::<Vec<_>>()
        };
        let loaded = scan.programs.iter_mut().map(|p| decompiler::decompile_program(&mut p.program)).collect();
        if lines(decompiler::decompile_program(&mut program)) == lines(loaded) {
            same += 1;
        } else {
            bad.push(path);
        }
    }
    assert!(bad.is_empty() && same > 0, "{same} the same, different: {bad:?}");
}

/// How many of the instructions of a listing (`llvm-objdump -d`) the
/// interpreters know.  Data between functions is listed as code too.
#[test]
#[ignore = "needs JARONA_LISTING"]
fn coverage() {
    use std::collections::{HashMap, HashSet};
    struct Plain(Vec<u8>);
    impl Memory for Plain {
        fn read(&self, addr: u64, buf: &mut [u8]) -> Option<()> {
            let at = (addr & 0x3fff) as usize;
            buf.copy_from_slice(self.0.get(at..at + buf.len())?);
            Some(())
        }
        fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
            let at = (addr & 0x3fff) as usize;
            self.0.get_mut(at..at + data.len())?.copy_from_slice(data);
            Some(())
        }
    }
    let text = std::fs::read_to_string(std::env::var("JARONA_LISTING").unwrap()).unwrap();
    let is_64 = text.contains("aarch64");
    let mut seen: HashMap<(u32, bool), (usize, &str)> = HashMap::new();
    for l in text.lines() {
        let Some((at, rest)) = l.split_once(": ") else { continue };
        let mut words = rest.split_whitespace();
        // (`fadd` looks like a number too: only Thumb has two)
        let most = words.clone().next().map_or(0, |w| if w.len() == 4 { 2 } else { 1 });
        let number = |w: &&str| matches!(w.len(), 4 | 8) && u32::from_str_radix(w, 16).is_ok();
        let code: Vec<&str> = words.clone().take(most).take_while(number).collect();
        if u64::from_str_radix(at.trim(), 16).is_err() || code.is_empty() {
            continue;
        }
        let thumb = code[0].len() == 4;
        let code_word = code.iter().enumerate().map(|(k, w)| u32::from_str_radix(w, 16).unwrap() << (16 * k)).sum();
        let name = words.nth(code.len()).unwrap_or("");
        // what ends a program, and what is no instruction
        if name.starts_with(['<', '.']) || matches!(name, "" | "udf" | "brk" | "hlt" | "bkpt" | "trap") {
            continue;
        }
        seen.entry((code_word, thumb)).or_insert((0, name)).0 += 1;
    }
    let mut mem = Plain(vec![0; 0x4000]);
    // addresses first; some need small or equal numbers
    let mut seed = 7;
    let mut runs = |(w, thumb): (u32, bool)| {
        (0..24).any(|k| {
            let value =
                |seed: &mut u64| if k == 0 || random(seed) % 2 == 0 { 0x2400 } else { [8, 0][random(seed) % 2] };
            mem.0[0x1000..0x1004].copy_from_slice(&w.to_le_bytes());
            if is_64 {
                let mut cpu = a64::Cpu::new();
                cpu.pc = 0x1000;
                cpu.x = std::array::from_fn(|r| if r == 31 { 0x2400 } else { value(&mut seed) });
                cpu.step(&mut mem, w).is_some()
            } else {
                let mut cpu = a32::Cpu::new();
                cpu.r = std::array::from_fn(|r| if r == 13 { 0x2400 } else { value(&mut seed) as u32 });
                cpu.r[15] = 0x1000;
                cpu.set_thumb(thumb);
                cpu.step(&mut mem).is_some()
            }
        })
    };
    let mut missing: Vec<(usize, &str, u32)> =
        seen.iter().filter(|(w, _)| !runs(**w)).map(|(w, (n, name))| (*n, *name, w.0)).collect();
    missing.sort_unstable_by(|a, b| b.cmp(a));
    let total: usize = seen.values().map(|v| v.0).sum();
    let known = total - missing.iter().map(|m| m.0).sum::<usize>();
    let names: HashSet<&str> = seen.values().map(|v| v.1).collect();
    println!(
        "{known} of {total} instructions ({:.3}%), {} mnemonics",
        known as f64 * 100.0 / total as f64,
        names.len()
    );
    println!("the most frequent others: {:x?}", &missing[..missing.len().min(12)]);
}
