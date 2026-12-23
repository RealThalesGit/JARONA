//! Loads a script with the gadget's own QuickJS, interpreted.
//!
//! Some gadgets scramble more than the strings: every number of the file, in
//! a way of its own.  No reader but theirs understands such a script, so that
//! one is used: its functions that make a runtime and a context and that read
//! byte code are found by trying, and run in memory that exists only here.
//! What they build is then recovered like the memory of a process.

use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};

use crate::bytecode::heap::{self, Image};

use super::{a32, a64, elf, Gadget, Memory};

/// The code and data of the library are at 0, imports at [`elf::IMPORTS`].
const INPUT: u64 = 0xa000_0000;
const STACK: u64 = 0xb000_0000;
const STACK_SIZE: usize = 0x10_0000;
const HEAP: u64 = 0x5000_0000;
const HEAP_64: u64 = 0x70_0000_0000;
const HEAP_SIZE: usize = 0x1000_0000;
/// The memory of the thread, and what is left of other libraries.
const THREAD: u64 = 0xc000_0000;
const RETURN: u64 = 0xc800_0000;
/// The functions of `JSMallocFunctions`, 16 bytes each, and that table.
const MANAGE: u64 = 0xc900_0000;
const TABLE: u64 = THREAD + 0x1000;

/// Instructions until a function must have asked for memory.
const SOON: usize = 3000;
/// And until it must be done, plus some for every byte of the script.
const LONG: usize = 10_000_000;
const PER_BYTE: usize = 1000;
/// Every block of memory is preceded by its size.
const BEFORE: usize = 16;

struct Region {
    addr: u64,
    data: Vec<u8>,
    writable: bool,
}

/// All there is for the interpreted code.
struct World<'a> {
    lib: &'a elf::Library<'a>,
    regions: Vec<Region>,
    heap: Vec<u8>,
    heap_at: u64,
    /// Blocks handed out.
    blocks: usize,
    /// What was overwritten, to take a trial back.
    undo: Vec<(u64, u8, [u8; 16])>,
    /// How far the script has been read.
    read_to: Cell<u64>,
    clock: u64,
    /// Why the last run ended, for messages.
    trouble: Option<String>,
    /// The same for the attempt that got furthest: blocks, reason.
    closest: (usize, Option<String>),
}

/// A state to come back to.
struct Mark(usize, usize);

impl<'a> World<'a> {
    fn new(lib: &'a elf::Library<'a>, script: &[u8]) -> Option<World<'a>> {
        let p = lib.pointer();
        let mut regions = Vec::new();
        for s in &lib.segments {
            let (d, addr) = lib.contents(s);
            let size = usize::try_from(s.memory).ok().filter(|m| *m < 1 << 28)?.max(d.len());
            let mut data = d.to_vec();
            data.resize(size, 0);
            regions.push(Region { addr, data, writable: !s.code });
        }
        for (&at, &to) in lib.pointers.iter().chain(&lib.links) {
            for r in &mut regions {
                if at >= r.addr && at - r.addr <= (r.data.len() as u64).saturating_sub(p as u64) {
                    let k = (at - r.addr) as usize;
                    r.data[k..k + p].copy_from_slice(&to.to_le_bytes()[..p]);
                    break;
                }
            }
        }
        let mut thread = vec![0; 0x2000];
        for k in 0..8 {
            let at = (TABLE - THREAD) as usize + k * p;
            thread[at..at + p].copy_from_slice(&(MANAGE + 16 * k as u64).to_le_bytes()[..p]);
        }
        regions.push(Region { addr: INPUT, data: script.to_vec(), writable: false });
        regions.push(Region { addr: STACK, data: vec![0; STACK_SIZE], writable: true });
        regions.push(Region { addr: THREAD, data: thread, writable: true });
        Some(World {
            lib,
            regions,
            heap: Vec::new(),
            heap_at: if lib.arm32 { HEAP } else { HEAP_64 },
            blocks: 0,
            undo: Vec::new(),
            read_to: Cell::new(0),
            clock: 1_600_000_000,
            trouble: None,
            closest: (0, None),
        })
    }

    fn mark(&mut self) -> Mark {
        self.undo.clear();
        Mark(self.heap.len(), self.blocks)
    }

    fn back(&mut self, m: &Mark) {
        while let Some((at, n, old)) = self.undo.pop() {
            if let Some(d) = self.place(at, usize::from(n)) {
                d.copy_from_slice(&old[..usize::from(n)]);
            }
        }
        self.heap.truncate(m.0);
        self.blocks = m.1;
        self.read_to.set(0);
    }

    fn get(&self, addr: u64, n: usize) -> Option<&[u8]> {
        let from = |base: u64, d: &'_ [u8]| {
            let k = usize::try_from(addr.checked_sub(base)?).ok()?;
            (k < d.len()).then_some(k)
        };
        if let Some(k) = from(self.heap_at, &self.heap) {
            return self.heap.get(k..k.checked_add(n)?);
        }
        self.regions.iter().find_map(|r| from(r.addr, &r.data).map(|k| (r, k))).and_then(|(r, k)| {
            if r.addr == INPUT {
                self.read_to.set(self.read_to.get().max((k + n) as u64));
            }
            r.data.get(k..k.checked_add(n)?)
        })
    }

    /// Memory that may be written.
    fn place(&mut self, addr: u64, n: usize) -> Option<&mut [u8]> {
        if addr >= self.heap_at && addr - self.heap_at < self.heap.len() as u64 {
            let k = (addr - self.heap_at) as usize;
            return self.heap.get_mut(k..k.checked_add(n)?);
        }
        let r =
            self.regions.iter_mut().find(|r| r.writable && addr >= r.addr && addr - r.addr < r.data.len() as u64)?;
        let k = (addr - r.addr) as usize;
        r.data.get_mut(k..k.checked_add(n)?)
    }

    fn allocate(&mut self, size: u64) -> u64 {
        let size = size as usize;
        if size > HEAP_SIZE - self.heap.len().min(HEAP_SIZE) {
            return 0;
        }
        let at = self.heap.len() + BEFORE;
        self.heap.resize(at + ((size + 15) & !15), 0);
        self.heap[at - BEFORE..at - BEFORE + 8].copy_from_slice(&(size as u64).to_le_bytes());
        self.blocks += 1;
        self.heap_at + at as u64
    }

    /// The size of a block, if `addr` is the start of one.
    fn block(&self, addr: u64) -> Option<u64> {
        let k = usize::try_from(addr.checked_sub(self.heap_at)?).ok()?.checked_sub(BEFORE)?;
        let size = u64::from_le_bytes(self.heap.get(k..k + 8)?.try_into().unwrap());
        (k % 16 == 0 && size as usize <= self.heap.len() - k - BEFORE).then_some(size)
    }

    fn again(&mut self, old: u64, size: u64) -> Option<u64> {
        let to = self.allocate(size);
        if old != 0 && to != 0 {
            self.copy(to, old, self.block(old)?.min(size))?;
        }
        Some(to)
    }

    fn copy(&mut self, to: u64, from: u64, n: u64) -> Option<()> {
        let data = if n == 0 { Vec::new() } else { self.get(from, usize::try_from(n).ok()?)?.to_vec() };
        self.store(to, &data)
    }

    fn store(&mut self, to: u64, data: &[u8]) -> Option<()> {
        data.chunks(16).enumerate().try_for_each(|(k, d)| self.write(to + 16 * k as u64, d))
    }

    /// The text at `addr`, without the zero that ends it.
    fn text(&self, addr: u64) -> Option<Vec<u8>> {
        let byte = |k: u64| self.get(addr + k, 1).map(|b| b[0]);
        let mut out = Vec::new();
        for k in 0..1 << 20 {
            match byte(k)? {
                0 => return Some(out),
                b => out.push(b),
            }
        }
        None
    }

    /// The arguments in a `va_list` that are not floating point.
    fn list(&self, at: u64) -> Option<Vec<u64>> {
        let p = self.lib.pointer() as u64;
        let number = |a: u64, n: usize| {
            let mut b = [0; 8];
            b[..n].copy_from_slice(self.get(a, n)?);
            Some(u64::from_le_bytes(b))
        };
        let words = |from: u64, n: u64| (0..n).map_while(|k| number(from + k * p, p as usize)).collect::<Vec<_>>();
        if self.lib.arm32 {
            return Some(words(at, 8));
        }
        // the rest of the registers saved, then the stack
        let (stack, top, left) = (number(at, 8)?, number(at + 8, 8)?, number(at + 24, 4)? as u32 as i32);
        let left = u64::from(left.min(0).unsigned_abs()).min(64);
        let mut v = words(top.wrapping_sub(left), left / 8);
        v.extend(words(stack, 8));
        Some(v)
    }

    /// `snprintf`, for texts and whole numbers.
    fn print(&mut self, to: u64, room: u64, format: u64, args: Vec<u64>) -> Option<u64> {
        let (format, mut args) = (self.text(format)?, args.into_iter());
        let (mut out, mut f) = (Vec::new(), format.into_iter().peekable());
        while let Some(c) = f.next() {
            if c != b'%' {
                out.push(c);
                continue;
            }
            let zeros = f.next_if_eq(&b'0').is_some();
            let mut width = 0;
            while let Some(d) = f.next_if(u8::is_ascii_digit) {
                width = (width * 10 + usize::from(d - b'0')).min(1000);
            }
            let mut long = 0;
            while f.next_if(|c| matches!(c, b'l' | b'z' | b'j')).is_some() {
                long += 1;
            }
            // (two registers each)
            if long > 1 && self.lib.arm32 {
                return None;
            }
            let wide = long > 0 && !self.lib.arm32;
            let mut whole = || args.next().map(|v| if wide { v } else { v & 0xffff_ffff });
            let piece = match f.next()? {
                b'%' => b"%".to_vec(),
                b'c' => vec![whole()? as u8],
                b'u' => whole()?.to_string().into_bytes(),
                b'x' => format!("{:x}", whole()?).into_bytes(),
                b'd' | b'i' if wide => (whole()? as i64).to_string().into_bytes(),
                b'd' | b'i' => (whole()? as i32).to_string().into_bytes(),
                b's' => self.text(args.next()?)?,
                _ => return None,
            };
            let fill = if zeros { b'0' } else { b' ' };
            out.extend(std::iter::repeat(fill).take(width.saturating_sub(piece.len())));
            out.extend(piece);
        }
        let length = out.len() as u64;
        if room > 0 {
            out.truncate(usize::try_from(room - 1).ok()?);
            out.push(0);
            self.store(to, &out)?;
        }
        Some(length)
    }

    /// What the functions of other libraries do, as far as they are needed.
    fn library(&mut self, name: &[u8], args: [u64; 8]) -> Option<u64> {
        let [a, b, c, ..] = args;
        let order = |x: &[u8], y: &[u8]| x.cmp(y) as i64 as u64;
        let index = |k: Option<usize>| k.map_or(0, |k| a + k as u64);
        Some(match name {
            b"malloc" => self.allocate(a),
            b"calloc" => self.allocate(a.checked_mul(b)?),
            b"realloc" => self.again(a, b)?,
            b"malloc_usable_size" => self.block(a)?,
            b"memcpy" | b"memmove" | b"__aeabi_memcpy" | b"__aeabi_memcpy4" | b"__aeabi_memcpy8"
            | b"__aeabi_memmove" | b"__aeabi_memmove4" | b"__aeabi_memmove8" | b"__memcpy_chk" | b"__memmove_chk" => {
                self.copy(a, b, c)?;
                a
            }
            b"memset" | b"__memset_chk" | b"__aeabi_memset" | b"__aeabi_memset4" | b"__aeabi_memset8"
            | b"__aeabi_memclr" | b"__aeabi_memclr4" | b"__aeabi_memclr8" => {
                let (value, n) = match name {
                    b"memset" | b"__memset_chk" => (b as u8, c),
                    _ if name.starts_with(b"__aeabi_memset") => (c as u8, b),
                    _ => (0, b),
                };
                if n > HEAP_SIZE as u64 {
                    return None;
                }
                self.store(a, &vec![value; n as usize])?;
                a
            }
            b"memcmp" | b"bcmp" if c == 0 => 0,
            b"memcmp" | b"bcmp" => order(self.get(a, c as usize)?, self.get(b, c as usize)?),
            b"memchr" => index(self.get(a, usize::try_from(c).ok()?)?.iter().position(|x| *x == b as u8)),
            b"strlen" | b"__strlen_chk" => self.text(a)?.len() as u64,
            b"strcmp" => order(&self.text(a)?, &self.text(b)?),
            b"strncmp" => {
                let first = |s: Vec<u8>| s.into_iter().take(c as usize).collect::<Vec<_>>();
                order(&first(self.text(a)?), &first(self.text(b)?))
            }
            b"strchr" | b"__strchr_chk" => {
                let mut s = self.text(a)?;
                s.push(0);
                index(s.iter().position(|x| *x == b as u8))
            }
            b"strrchr" | b"__strrchr_chk" => {
                let mut s = self.text(a)?;
                s.push(0);
                index(s.iter().rposition(|x| *x == b as u8))
            }
            b"gettimeofday" | b"clock_gettime" | b"__gettimeofday_time64" | b"__clock_gettime64" => {
                self.clock += 1;
                let now = self.clock.to_le_bytes();
                let p = if name.ends_with(b"64") { 8 } else { self.lib.pointer() };
                let at = if name.ends_with(b"gettimeofday") || name.ends_with(b"day_time64") { a } else { b };
                self.write(at, &now[..p])?;
                self.write(at + p as u64, &now[..p])?;
                0
            }
            b"snprintf" => self.print(a, b, c, args[3..].to_vec())?,
            b"__snprintf_chk" => self.print(a, b, args[4], args[5..].to_vec())?,
            b"vsnprintf" => self.print(a, b, c, self.list(args[3])?)?,
            b"__vsnprintf_chk" => self.print(a, b, args[4], self.list(args[5])?)?,
            b"free" | b"getpid" | b"gettid" => 0,
            _ if name.starts_with(b"pthread_mutex_") || name.starts_with(b"pthread_cond_") => 0,
            _ => return None,
        })
    }

    /// Call a function: its result, in two registers.
    fn invoke(&mut self, function: u64, args: [u64; 4], limit: usize) -> Option<[u64; 2]> {
        let stack = STACK + STACK_SIZE as u64 - 0x1000;
        self.trouble = None;
        if self.lib.arm32 {
            let mut cpu = a32::Cpu::new();
            args.iter().zip(&mut cpu.r).for_each(|(v, r)| *r = *v as u32);
            cpu.r[13] = stack as u32;
            let done = cpu.run(self, function as u32, RETURN as u32, limit);
            if done.is_none() && self.trouble.is_none() {
                self.trouble = Some(format!("at {:#x}", cpu.r[15]));
            }
            done?;
            return Some([cpu.r[0], cpu.r[1]].map(u64::from));
        }
        let mut cpu = a64::Cpu::new();
        cpu.x[..4].copy_from_slice(&args);
        cpu.x[31] = stack;
        let done = cpu.run(self, function, RETURN, limit);
        if done.is_none() && self.trouble.is_none() {
            self.trouble = Some(format!("at {:#x}", cpu.pc));
        }
        done?;
        Some([cpu.x[0], cpu.x[1]])
    }

    /// What was not found, and where the best attempt ended.
    fn missing(&self, what: &str) -> String {
        match &self.closest.1 {
            Some(why) => format!("{what} (the closest one stopped {why})"),
            None => what.into(),
        }
    }

    /// The first of `functions` that does what `fits` wants of it.  What it
    /// did stays.
    fn find(
        &mut self,
        functions: &[u64],
        args: [u64; 4],
        limit: usize,
        soon: impl Fn(&World, &Mark) -> bool,
        fits: impl Fn(&World, &Mark, [u64; 2]) -> bool,
    ) -> Option<[u64; 2]> {
        self.closest = (0, None);
        for &f in functions {
            let m = self.mark();
            let done = self.invoke(f, args, SOON);
            if let Some(v) = done.filter(|v| fits(self, &m, *v)) {
                return Some(v);
            }
            let promising = done.is_none() && soon(self, &m);
            self.back(&m);
            if !promising {
                continue;
            }
            // one that builds something writes all the time; one that waits
            // in a loop does not; and the reader gets further and further,
            // or needs more memory
            let (mut steps, mut read, mut end) = (limit.min(5 * SOON), 0, None);
            loop {
                let m = self.mark();
                let done = self.invoke(f, args, steps);
                if let Some(v) = done.filter(|v| fits(self, &m, *v)) {
                    return Some(v);
                }
                // with more steps, the same: it ends by itself
                let last = end.replace((self.undo.len(), self.trouble.clone()));
                let ends = done.is_some() || last == end;
                if self.trouble.is_some() && self.blocks - m.1 > self.closest.0 {
                    self.closest = (self.blocks - m.1, self.trouble.take());
                }
                let further = self.read_to.replace(0);
                let same = self.blocks == m.1;
                let stuck = further > 0 && same && (further <= read || steps >= 500 * SOON);
                let idle = self.undo.len() < steps.min(50 * SOON) / 150 || stuck;
                self.back(&m);
                if ends || idle || steps == limit {
                    break;
                }
                (steps, read) = (limit.min(10 * steps), further);
            }
        }
        None
    }
}

impl Memory for World<'_> {
    fn read(&self, addr: u64, buf: &mut [u8]) -> Option<()> {
        buf.copy_from_slice(self.get(addr, buf.len())?);
        Some(())
    }

    fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        let mut old = [0; 16];
        let n = data.len();
        let d = self.place(addr, n)?;
        old[..n].copy_from_slice(d);
        d.copy_from_slice(data);
        self.undo.push((addr, n as u8, old));
        Some(())
    }

    fn thread(&self) -> u64 {
        THREAD + 0x800
    }

    fn import(&mut self, addr: u64, args: [u64; 8]) -> Option<u64> {
        if addr < MANAGE {
            return None;
        }
        // (the first argument is the state, except of the last)
        match addr.wrapping_sub(MANAGE) {
            0 => return Some(self.allocate(args[1])),
            16 => return Some(0),
            32 if args[2] == 0 => return Some(0),
            32 => return self.again(args[1], args[2]),
            48 => return self.block(args[0]),
            _ => {}
        }
        let name = self.lib.import(addr)?;
        let v = self.library(name, args);
        if v.is_none() {
            self.trouble = Some(format!("calling {}", String::from_utf8_lossy(name)));
        }
        v
    }
}

/// Functions that nothing calls in the usual way: those the library exports,
/// those another ends with a
/// jump to, those only pointers lead to, and what A32 code calls.
fn others(lib: &elf::Library, known: &[u64]) -> Vec<u64> {
    let known: HashSet<u64> = known.iter().copied().collect();
    let word = |at: u64| lib.value(at, 4).unwrap_or(0) as u32;
    // the first instruction makes room on the stack
    let starts = |at: u64| match (lib.arm32, at & 1 != 0) {
        (true, true) => word(at & !1) & 0xfe00 == 0xb400 || word(at & !1) & 0xffff == 0xe92d,
        (true, false) => at & 3 == 0 && word(at) & 0xffff_4000 == 0xe92d_4000,
        _ => {
            let w = word(at);
            // sub sp, sp, #..; stp or str .., [sp, #-..]!
            w & 0xff80_03ff == 0xd100_03ff || w & 0xffc0_03e0 == 0xa980_03e0 || w & 0xffe0_0fe0 == 0xf800_0fe0
        }
    };
    let signed = |v: u32, bits: u32| i64::from((v << (32 - bits)) as i32 >> (32 - bits)) as u64;
    let mut out: BTreeSet<u64> = BTreeSet::new();
    for s in lib.segments.iter().filter(|s| s.code) {
        let (d, addr) = lib.contents(s);
        for (k, w) in d.chunks_exact(4).enumerate() {
            let (w, at) = (u32::from_le_bytes(w.try_into().unwrap()), addr.wrapping_add(4 * k as u64));
            if !lib.arm32 && w >> 26 == 5 {
                out.insert(at.wrapping_add(signed((w & 0x3ff_ffff) << 2, 28)));
            } else if lib.arm32 && w >> 25 == 0b111_0101 {
                out.insert(at.wrapping_add(8).wrapping_add(signed((w & 0xff_ffff) << 2, 26)) & 0xffff_ffff);
            }
        }
        for k in 0..if lib.arm32 { d.len() / 2 } else { 0 } {
            // b.w
            let at = addr.wrapping_add(2 * k as u64);
            let w = word(at).rotate_left(16);
            if w & 0xf800_d000 == 0xf000_9000 {
                let s = w >> 26 & 1;
                let i = |k: u32| !(w >> k ^ s) & 1;
                let v = s << 24 | i(13) << 23 | i(11) << 22 | (w >> 16 & 0x3ff) << 12 | (w & 0x7ff) << 1;
                out.insert((at.wrapping_add(4).wrapping_add(signed(v, 25)) & 0xffff_ffff) | 1);
            }
        }
    }
    out.extend(lib.pointers.values());
    out.retain(|f| starts(*f));
    out.extend(&lib.exports);
    out.into_iter().filter(|f| !known.contains(f)).collect()
}

/// The memory of the gadget once it has read `script`.
pub(super) fn load(gadget: &Gadget, script: &[u8]) -> Result<Image, String> {
    let lib = &gadget.lib;
    let mut w = World::new(lib, script).ok_or("the gadget is damaged")?;
    let mut functions = gadget.functions().to_vec();
    functions.extend(others(lib, &functions));
    let functions = &functions[..];
    let asked = |w: &World, m: &Mark| w.blocks > m.1;
    let new = |w: &World, m: &Mark, at: u64| at > w.heap_at + m.0 as u64 && w.block(at).is_some_and(|size| size >= 100);
    let grown = |w: &World, m: &Mark| (w.heap.len() - m.0) / lib.pointer();
    // (its atoms are a block each, or QuickJS 2026 divides a few large ones)
    let blocks = w.blocks;
    let [runtime, _] = w
        .find(functions, [TABLE, 0, 0, 0], LONG, asked, |w, m, v| {
            (w.blocks >= m.1 + 150 || grown(w, m) >= 3500) && new(w, m, v[0])
        })
        .ok_or_else(|| w.missing("the function that makes a runtime was not found"))?;
    let divides = w.blocks < blocks + 150;
    let args = [runtime, 0, 0, 0];
    let context = if divides {
        // a context is larger than what a function clears by chance
        let started = |w: &World, m: &Mark| asked(w, m) || w.undo.len() >= 30;
        w.find(functions, args, LONG / 4, started, |w, m, v| {
            grown(w, m) >= 11_000 && v[0] > w.heap_at && w.get(v[0], 64).is_some()
        })
    } else {
        w.find(functions, args, LONG, asked, |w, m, v| w.blocks >= m.1 + 400 && new(w, m, v[0]))
    };
    let [context, _] = context.ok_or_else(|| w.missing("the function that makes a context was not found"))?;
    // code or a module: the tags -2 and -3
    let read = |w: &World, m: &Mark, v: [u64; 2]| {
        matches!(v[1] as u32 as i32, -2 | -3)
            && if divides {
                v[0] > w.heap_at && w.get(v[0], 64).is_some()
            } else {
                w.blocks > m.1 && w.block(v[0]).is_some()
            }
    };
    let (mut at, mut found) = (0, false);
    while at < script.len() as u64 {
        let args = [context, INPUT + at, script.len() as u64 - at, 1];
        let started = |w: &World, m: &Mark| {
            // the version, how many atoms, the first of them
            w.read_to.get() >= at + if divides { 4 } else { 1 } && (divides || asked(w, m))
        };
        w.read_to.set(0);
        if w.find(functions, args, LONG / 10 + PER_BYTE * script.len(), started, read).is_none() {
            break;
        }
        found = true;
        let to = w.read_to.get();
        if to <= at {
            break;
        }
        at = to;
    }
    if !found {
        return Err(w.missing("no function of the gadget reads this script"));
    }
    let mut data = Vec::new();
    let mut map = String::new();
    // (as in a process, memory goes on for a while after the last object)
    w.heap.resize(w.heap.len() + 4096, 0);
    let heap = Region { addr: w.heap_at, data: std::mem::take(&mut w.heap), writable: true };
    for r in w.regions.iter().filter(|r| r.addr < INPUT).chain([&heap]) {
        let prot = if r.writable { "rw-" } else { "r--" };
        map.push_str(&format!("{:#x} {:#x} {:#x} {prot}\n", data.len(), r.addr, r.data.len()));
        data.extend_from_slice(&r.data);
    }
    let image = Image::from_dump(data, &map)?;
    // (something else may look like the reader)
    if heap::recover(&image).functions == 0 {
        return Err("what the gadget made of the script holds no code".into());
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library with nothing in it but an empty dynamic section.
    fn empty(is_32: bool) -> Vec<u8> {
        let mut d = vec![0; 0x100];
        d[..6].copy_from_slice(&[0x7f, b'E', b'L', b'F', if is_32 { 1 } else { 2 }, 1]);
        d[18] = if is_32 { 40 } else { 183 };
        // one header, at 0x40, of the type of that section
        d[if is_32 { 28 } else { 32 }] = 0x40;
        d[if is_32 { 44 } else { 56 }] = 1;
        d[0x40] = 2;
        d
    }

    fn world(is_32: bool, f: impl FnOnce(&mut World)) {
        let d = empty(is_32);
        let lib = elf::Library::new(&d).unwrap();
        f(&mut World::new(&lib, b"script").unwrap());
    }

    #[test]
    fn takes_a_trial_back() {
        for is_32 in [true, false] {
            world(is_32, |w| {
                let call = |w: &mut World, name: &[u8], a, b, c| w.library(name, [a, b, c, 0, 0, 0, 0, 0]).unwrap();
                let p = call(w, b"malloc", 5, 0, 0);
                w.store(p, b"abcde").unwrap();
                let m = w.mark();
                let q = call(w, b"realloc", p, 9, 0);
                assert_eq!((w.block(q), w.get(q, 5)), (Some(9), Some(&b"abcde"[..])));
                w.store(p, b"xyz").unwrap();
                w.back(&m);
                assert_eq!(w.get(p, 5), Some(&b"abcde"[..]));
                // the heap is as it was: the same place again
                assert_eq!(call(w, b"malloc", 9, 0, 0), q);
            });
        }
    }

    #[test]
    fn prints() {
        for is_32 in [true, false] {
            world(is_32, |w| {
                let at = w.library(b"malloc", [64, 0, 0, 0, 0, 0, 0, 0]).unwrap();
                w.store(at, b"get %s:%02x %d%%\0name\0").unwrap();
                let args = [at + 40, 24, at, at + 17, 10, u64::from(-3i32 as u32), 0, 0];
                assert_eq!(w.library(b"snprintf", args), Some(15));
                assert_eq!(w.text(at + 40).unwrap(), b"get name:0a -3%");
                // cut off, but with its end; the whole length
                assert_eq!(w.library(b"snprintf", [args[0], 4, at, at + 17, 10, 0, 0, 0]), Some(14));
                assert_eq!(w.text(at + 40).unwrap(), b"get");
            });
        }
    }
}
