//! An ARM library as it would be in memory, loaded at address 0.

use std::collections::BTreeMap;

/// Where functions and data of other libraries seem to be: 16 bytes each.
pub(super) const IMPORTS: u64 = 0xf000_0000;

pub(super) struct Segment {
    addr: u64,
    offset: u64,
    size: u64,
    /// Its size in memory: what the file lacks is zero.
    pub memory: u64,
    pub code: bool,
}

pub(super) struct Library<'a> {
    pub data: &'a [u8],
    /// 32-bit ARM, not ARM64.
    pub arm32: bool,
    pub segments: Vec<Segment>,
    /// Pointers into the library that the dynamic linker would fill in.
    pub pointers: BTreeMap<u64, u64>,
    /// Those it finds by name, and the names of what is not in the library.
    pub links: BTreeMap<u64, u64>,
    imports: Vec<&'a [u8]>,
    /// Functions it offers to others.
    pub exports: Vec<u64>,
}

fn le(d: &[u8], at: u64, size: usize) -> Option<u64> {
    let at = usize::try_from(at).ok()?;
    let mut b = [0; 8];
    b[..size].copy_from_slice(d.get(at..at.checked_add(size)?)?);
    Some(u64::from_le_bytes(b))
}

impl<'a> Library<'a> {
    /// `None` if `data` is not a little-endian ARM library.
    pub fn new(data: &'a [u8]) -> Option<Library<'a>> {
        let arm32 = match (data.get(..6)?, le(data, 18, 2)?) {
            (b"\x7fELF\x02\x01", 183) => false,
            (b"\x7fELF\x01\x01", 40) => true,
            _ => return None,
        };
        let mut lib = Library {
            data,
            arm32,
            segments: Vec::new(),
            pointers: BTreeMap::new(),
            links: BTreeMap::new(),
            imports: Vec::new(),
            exports: Vec::new(),
        };
        let p = lib.pointer();
        let (headers, count) = if arm32 { (28, 44) } else { (32, 56) };
        let (headers, count) = (le(data, headers, p)?, le(data, count, 2)?);
        let mut dynamic = None;
        for k in 0..count {
            let h = headers.checked_add(k * if arm32 { 32 } else { 56 })?;
            let field = |a32: u64, a64: u64| le(data, h.checked_add(if arm32 { a32 } else { a64 })?, p);
            let (offset, addr, size) = (field(4, 8)?, field(8, 16)?, field(16, 32)?);
            let memory = field(20, 40)?;
            let flags = le(data, h.checked_add(if arm32 { 24 } else { 4 })?, 4)?;
            match le(data, h, 4)? {
                1 => lib.segments.push(Segment { addr, offset, size, memory, code: flags & 1 != 0 }),
                2 => dynamic = Some((offset, size)),
                _ => {}
            }
        }
        let (at, size) = dynamic?;
        let mut tags = [None; 24];
        for k in 0..size.min(data.len() as u64) / (2 * p as u64) {
            let at = at.checked_add(k * 2 * p as u64)?;
            let (tag, value) = (le(data, at, p)?, le(data, at.checked_add(p as u64)?, p)?);
            match tag {
                0 => break,
                1..=23 => tags[tag as usize] = Some(value),
                _ => {}
            }
        }
        // DT_REL or DT_RELA, and DT_JMPREL
        let (table, size) = if arm32 { (tags[17], tags[18]) } else { (tags[7], tags[8]) };
        for (table, size) in [(table, size), (tags[23], tags[2])] {
            if let (Some(table), Some(size)) = (table, size) {
                lib.relocate(table, size, tags[6], tags[5]);
            }
        }
        lib.exports = lib.exported(tags[6], tags[5]).unwrap_or_default();
        Some(lib)
    }

    /// The functions of the symbol table, which the names follow.
    fn exported(&self, symbols: Option<u64>, names: Option<u64>) -> Option<Vec<u64>> {
        let (from, to) = (self.offset(symbols?)?, self.offset(names?)?);
        let (entry, value, info) = if self.arm32 { (16, 4, 12) } else { (24, 8, 4) };
        let count = to.checked_sub(from)?.min(self.data.len() as u64) / entry;
        let function = |k: u64| {
            let at = from + k * entry;
            let v = le(self.data, at + value, self.pointer())?;
            (le(self.data, at + info, 1)? & 15 == 2 && v != 0).then_some(v)
        };
        Some((0..count).filter_map(function).collect())
    }

    fn relocate(&mut self, table: u64, size: u64, symbols: Option<u64>, names: Option<u64>) {
        let Some(table) = self.offset(table) else { return };
        let p = self.pointer();
        let entry = if self.arm32 { 8 } else { 24 };
        for k in 0..size.min(self.data.len() as u64) / entry {
            let at = table.saturating_add(k * entry);
            let (Some(place), Some(info)) = (le(self.data, at, p), le(self.data, at.saturating_add(p as u64), p))
            else {
                break;
            };
            let (kind, symbol) = if self.arm32 { (info & 0xff, info >> 8) } else { (info & 0xffff_ffff, info >> 32) };
            let added =
                if self.arm32 { self.value(place, p) } else { le(self.data, at.saturating_add(16), p) }.unwrap_or(0);
            match (self.arm32, kind) {
                // R_ARM_RELATIVE, R_AARCH64_RELATIVE
                (true, 23) | (false, 0x403) => {
                    self.pointers.insert(place, added);
                }
                // ABS, GLOB_DAT, JUMP_SLOT
                (true, 2 | 21 | 22) | (false, 257 | 1025 | 1026) => {
                    if let Some(to) = self.symbol(symbol, symbols, names) {
                        self.links.insert(place, to);
                    }
                }
                _ => {}
            }
        }
    }

    /// The address of a symbol, or one made up if it is in another library.
    fn symbol(&mut self, k: u64, symbols: Option<u64>, names: Option<u64>) -> Option<u64> {
        let p = self.pointer();
        let (entry, value) = if self.arm32 { (16, 4) } else { (24, 8) };
        let s = self.offset(symbols?)?.checked_add(k * entry)?;
        let value = le(self.data, s.checked_add(value)?, p)?;
        if value != 0 {
            return Some(value);
        }
        let name = self.offset(names?.checked_add(le(self.data, s, 4)?)?)? as usize;
        let name = self.data.get(name..)?;
        let name = &name[..name.iter().take(64).position(|&b| b == 0)?];
        self.imports.push(name);
        Some(IMPORTS + 16 * (self.imports.len() as u64 - 1))
    }

    /// The size of a pointer.
    pub fn pointer(&self) -> usize {
        if self.arm32 {
            4
        } else {
            8
        }
    }

    pub fn is_import(&self, addr: u64) -> bool {
        addr >= IMPORTS && (addr - IMPORTS) / 16 < self.imports.len() as u64
    }

    /// The name of the function of another library at `addr`.
    pub fn import(&self, addr: u64) -> Option<&'a [u8]> {
        self.is_import(addr).then(|| self.imports[(addr - IMPORTS) as usize / 16])
    }

    fn offset(&self, addr: u64) -> Option<u64> {
        let s = self.segments.iter().find(|s| addr >= s.addr && addr - s.addr < s.size)?;
        s.offset.checked_add(addr - s.addr)
    }

    /// A number as the file has it.
    pub fn value(&self, addr: u64, size: usize) -> Option<u64> {
        le(self.data, self.offset(addr)?, size)
    }

    /// Memory after loading.
    pub fn read(&self, addr: u64, buf: &mut [u8]) -> Option<()> {
        if buf.len() == self.pointer() {
            if let Some(p) = self.pointers.get(&addr).or_else(|| self.links.get(&addr)) {
                buf.copy_from_slice(&p.to_le_bytes()[..buf.len()]);
                return Some(());
            }
        }
        let at = usize::try_from(self.offset(addr)?).ok()?;
        buf.copy_from_slice(self.data.get(at..at.checked_add(buf.len())?)?);
        Some(())
    }

    /// The contents of a segment, and its address.
    pub fn contents(&self, s: &Segment) -> (&'a [u8], u64) {
        let from = s.offset.min(self.data.len() as u64) as usize;
        let to = s.offset.saturating_add(s.size).min(self.data.len() as u64) as usize;
        (&self.data[from..to.max(from)], s.addr)
    }

    /// The texts that look like a release of Frida.
    pub fn releases(&self) -> Vec<[u32; 3]> {
        let number = |s: &[u8]| {
            let text = std::str::from_utf8(s).ok()?;
            let v: Vec<u32> = text.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
            v.try_into().ok()
        };
        self.data.split(|&b| b == 0).filter(|s| (6..=9).contains(&s.len())).filter_map(number).collect()
    }

    /// The system and processor, as Frida names them.
    pub fn target(&self) -> &'static str {
        // the note of the NDK
        let android = self.data.windows(12).any(|w| w == b"\x01\0\0\0Android\0");
        match (android, self.arm32) {
            (true, true) => "android-arm",
            (true, false) => "android-arm64",
            (false, true) => "linux-armhf",
            (false, false) => "linux-arm64",
        }
    }
}
