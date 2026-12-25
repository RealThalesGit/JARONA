//! Recovery of compiled functions from a process memory image (`--heap`).
//!
//! A runtime that loaded a script keeps no serialised copy of it: the
//! blob is freed once `JS_ReadObject` has turned it into live
//! `JSFunctionBytecode` objects.  Those objects still hold everything the
//! serialised form holds (byte code, locals, closure variables, constant
//! pool, debug information), only with pointers and runtime atom numbers.
//! This module finds them in a memory image, resolves the atoms through the
//! runtime's atom array, and rebuilds [`Program`]s for the decompiler.
//!
//! The layouts are those of QuickJS 2020-09-06 to 2024-01-13 and of Frida's
//! fork of the same releases (they are identical), for 32-bit (NaN-boxed
//! values) and 64-bit processes, little-endian.

use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::RangeInclusive;
use std::sync::Arc;

use crate::gadget::Numbering;

use super::jsstring::JsString;
use super::opcodes::{score_walk, Dialect, Era, Fmt};
use super::value::{
    bignum_to_decimal, twos_complement_to_decimal, AtomTable, ClosureVar, DebugInfo, ExportEntry, Flavor, FuncFlags,
    Function, ImportEntry, Module, Program, Value, VarDef, ATOM_TAG_INT, CLOSURE_ARG, CLOSURE_LOCAL,
    CLOSURE_MODULE_DECL, CLOSURE_REF, MAX_BYTECODE_LEN, MAX_CPOOL, MAX_STRING_LEN,
};

/// One mapped range of the image.
#[derive(Clone, Debug)]
struct Seg {
    addr: u64,
    len: u64,
    off: usize,
    writable: bool,
}

/// A memory image: the bytes of a dump plus the address of each range.
#[derive(Clone)]
pub struct Image {
    data: Vec<u8>,
    segs: Vec<Seg>,
    /// Pointer size of the process (4 or 8).
    pub ptr: u64,
    /// What was seen of the process it was read from, for messages.
    pub note: String,
    /// The opcodes of its QuickJS, when they are not the usual ones.
    pub numbering: Option<Arc<Numbering>>,
}

impl Image {
    /// `data` is the dump; `map` lists its ranges, one per line:
    /// `<file offset> <address> <size> <protection> [path]` (the format
    /// written by `tools/frida-dump.js`).  Numbers may be hex (`0x…`) or
    /// decimal.
    pub fn from_dump(data: Vec<u8>, map: &str) -> Result<Image, String> {
        let num = |s: &str| -> Option<u64> {
            match s.strip_prefix("0x") {
                Some(h) => u64::from_str_radix(h, 16).ok(),
                None => s.parse().ok(),
            }
        };
        let mut segs = Vec::new();
        for (n, line) in map.lines().enumerate() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.is_empty() || f[0].starts_with('#') {
                continue;
            }
            let bad = || format!("map line {}: expected `offset address size protection`", n + 1);
            if f.len() < 4 {
                return Err(bad());
            }
            let (off, addr, len) = (num(f[0]).ok_or_else(bad)?, num(f[1]).ok_or_else(bad)?, num(f[2]).ok_or_else(bad)?);
            if off.checked_add(len).map_or(true, |e| e > data.len() as u64) {
                return Err(format!("map line {}: range past the end of the dump", n + 1));
            }
            // user-space addresses (pointer arithmetic below cannot overflow)
            if addr.checked_add(len).map_or(true, |e| e > 1 << 56) {
                return Err(format!("map line {}: address out of range", n + 1));
            }
            segs.push(Seg { addr, len, off: off as usize, writable: f[3].as_bytes().get(1) == Some(&b'w') });
        }
        if segs.is_empty() {
            return Err("the map lists no ranges".into());
        }
        segs.sort_by_key(|s| s.addr);
        // an object can lie across two of them
        segs.dedup_by(|s, last| {
            let next =
                (s.addr, s.off, s.writable) == (last.addr + last.len, last.off + last.len as usize, last.writable);
            last.len += if next { s.len } else { 0 };
            next
        });
        let ptr = if segs.iter().any(|s| s.addr + s.len > 1 << 32) { 8 } else { 4 };
        Ok(Image { data, segs, ptr, note: String::new(), numbering: None })
    }

    /// Write the image to `path` and its ranges to `path`.map, as
    /// [`Image::from_dump`] reads them.
    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        let mut map = path.as_os_str().to_owned();
        map.push(".map");
        let mut text = String::new();
        for s in &self.segs {
            let prot = if s.writable { "rw-" } else { "r--" };
            text.push_str(&format!("0x{:x} 0x{:x} {} {prot}\n", s.off, s.addr, s.len));
        }
        std::fs::write(path, &self.data).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::write(&map, text).map_err(|e| format!("{}: {e}", map.to_string_lossy()))
    }

    /// Bytes of memory held.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn len(&self) -> usize {
        self.data.len()
    }

    fn slice(&self, addr: u64, n: u64) -> Option<&[u8]> {
        let k = self.segs.partition_point(|s| s.addr <= addr).checked_sub(1)?;
        let s = &self.segs[k];
        let rel = addr - s.addr;
        if rel.checked_add(n)? > s.len {
            return None;
        }
        let start = s.off + rel as usize;
        self.data.get(start..start + n as usize)
    }

    fn readable(&self, addr: u64, n: u64) -> bool {
        self.slice(addr, n).is_some()
    }
    fn u8(&self, a: u64) -> Option<u8> {
        self.slice(a, 1).map(|b| b[0])
    }
    fn u16(&self, a: u64) -> Option<u16> {
        self.slice(a, 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&self, a: u64) -> Option<u32> {
        self.slice(a, 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn u64(&self, a: u64) -> Option<u64> {
        self.slice(a, 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
    }
    /// A pointer field; Android's tagged heap pointers lose their top byte.
    fn ptr(&self, a: u64) -> Option<u64> {
        if self.ptr == 8 {
            self.u64(a).map(|p| p & 0x00ff_ffff_ffff_ffff)
        } else {
            self.u32(a).map(u64::from)
        }
    }
}

/// Field offsets of the runtime structures for one pointer size.
struct Layout {
    p: u64,
    /// QuickJS 2026 (Frida 17.24 and later): the reference count and the
    /// GC type live in an 8-byte allocator header before the object, and
    /// several structures changed.
    q2026: bool,
    /// `JSGCObjectHeader.link`.  Under MSVC (the Windows gadgets)
    /// bit-fields of different types do not share storage, which moves it
    /// and the `JSString` fields.
    link: u64,
    /// `JSString`: the length word (31 bits), the byte holding the wide
    /// flag (none: the flag is bit 31 of the length word), the characters.
    str_len: u64,
    str_wide: Option<u64>,
    str_chars: u64,
    /// `JSVarDef` / `JSBytecodeVarDef` size.
    vardef_size: u64,
    /// `JS_TAG_FIRST` and `JS_TAG_FLOAT64`.
    tag_first: i32,
    tag_float64: i32,
    js_mode: u64,
    bc_buf: u64,
    bc_len: u64,
    func_name: u64,
    vardefs: u64,
    closure_var: u64,
    arg_count: u64,
    realm: u64,
    cpool: u64,
    cpool_count: u64,
    closure_var_count: u64,
    filename: u64,
    line_num: u64,
    size: u64,
    value_size: u64,
    /// `JSObject`: the flags (the byte, the bit of `fast_array`), the class,
    /// the properties, what depends on the class.
    obj_fast: (u64, u8),
    obj_class: u64,
    obj_prop: u64,
    obj_u: u64,
    /// `JSContext.rt`.
    ctx_rt: u64,
    /// `JSRuntime.atom_size` / `JSRuntime.atom_array`.
    rt_atom_size: u64,
    rt_atom_array: u64,
}

impl Layout {
    fn new(p: u64, q2026: bool, msvc: bool) -> Layout {
        if q2026 {
            return Layout::new_2026(p, msvc);
        }
        let align = |x: u64| x.div_ceil(p) * p;
        // ref_count, the GC type, mark and two padding fields, list_head:
        // MSVC gives the enum bit-field its own int
        let link = if msvc { align(12) } else { 8 };
        let hdr = link + 2 * p;
        let bc_buf = align(hdr + 3); // js_mode, two bytes of flags
        let vardefs = bc_buf + p + 8;
        let arg_count = vardefs + 2 * p;
        let realm = align(arg_count + 8);
        let cpool = realm + p;
        let filename = cpool + p + 8;
        let mf_state_info = 9 * p; // JSMallocFunctions, JSMallocState, rt_info
        Layout {
            p,
            q2026: false,
            link,
            str_len: 4,
            str_wide: if msvc { Some(8) } else { None },
            str_chars: if msvc { 24 } else { 16 },
            // MSVC: `func_pool_idx : 24` gets its own int
            vardef_size: if msvc { 20 } else { 16 },
            tag_first: -11,
            tag_float64: 7,
            js_mode: hdr,
            bc_buf,
            bc_len: bc_buf + p,
            func_name: bc_buf + p + 4,
            vardefs,
            closure_var: vardefs + p,
            arg_count,
            realm,
            cpool,
            cpool_count: cpool + p,
            closure_var_count: cpool + p + 4,
            filename,
            line_num: filename + 4,
            size: align(filename + 16) + 2 * p,
            value_size: if p == 8 { 16 } else { 8 },
            obj_fast: (5, 3),
            obj_class: 6,
            obj_prop: hdr + p,
            obj_u: hdr + 3 * p,
            ctx_rt: hdr,
            rt_atom_size: mf_state_info + 8,
            rt_atom_array: align(mf_state_info + 16) + p,
        }
    }

    /// QuickJS 2026 (offsets checked with `offsetof` on 64- and 32-bit
    /// builds of Frida's fork).
    fn new_2026(p: u64, msvc: bool) -> Layout {
        let align = |x: u64| x.div_ceil(p) * p;
        let hdr = 2 * p; // list_head only
        let bc_buf = align(hdr + 3);
        let vardefs = bc_buf + p + 8;
        let arg_count = vardefs + 2 * p;
        let realm = align(arg_count + 10); // five u16 counts
        let cpool = realm + p;
        let filename = cpool + p + 8;
        Layout {
            p,
            q2026: true,
            link: 0,
            str_len: 0,
            str_wide: if msvc { Some(4) } else { None },
            str_chars: if msvc { 20 } else { 12 },
            vardef_size: 12,
            tag_first: -9,
            tag_float64: 8,
            js_mode: hdr,
            bc_buf,
            bc_len: bc_buf + p,
            func_name: bc_buf + p + 4,
            vardefs,
            closure_var: vardefs + p,
            arg_count,
            realm,
            cpool,
            cpool_count: cpool + p,
            closure_var_count: cpool + p + 4,
            filename,
            line_num: 0,
            size: align(filename + 12) + 2 * p,
            value_size: if p == 8 { 16 } else { 8 },
            obj_fast: (hdr, 4),
            obj_class: hdr + 2,
            obj_prop: hdr + 8 + p,
            obj_u: hdr + 8 + 2 * p,
            ctx_rt: hdr,
            // JSMallocContext (62 list heads, a header, the malloc
            // functions and state) and rt_info come first
            rt_atom_size: if p == 8 { 1080 } else { 548 },
            rt_atom_array: if p == 8 { 1096 } else { 560 },
        }
    }

    /// GC object type of the object at `a`.
    fn gc_type(&self, img: &Image, a: u64) -> Option<u8> {
        let (at, mask) = if self.q2026 { (a.checked_sub(5)?, 0x7f) } else { (a + 4, 0xf) };
        Some(img.u8(at)? & mask)
    }

    /// The same for an object `off` bytes into a range of memory.
    fn gc_type_at(&self, memory: &[u8], off: u64) -> Option<u8> {
        let (at, mask) = if self.q2026 { (off.checked_sub(5)?, 0x7f) } else { (off + 4, 0xf) };
        Some(memory.get(at as usize)? & mask)
    }

    /// Reference count of the object at `a`.
    fn ref_count(&self, img: &Image, a: u64) -> Option<i32> {
        if self.q2026 {
            Some(img.u32(a.checked_sub(4)?)? as i32)
        } else {
            Some(img.u32(a)? as i32)
        }
    }

    /// `JSGCObjectHeader.link`.
    fn link(&self) -> u64 {
        self.link
    }
}

const GC_JS_OBJECT: u8 = 0;
const GC_FUNCTION_BYTECODE: u8 = 1;
const GC_JS_CONTEXT: u8 = 5;

// JSValue tags (identical in every supported release).
const TAG_STRING: i32 = -7;
const TAG_BIG_INT: i32 = -10;
/// The same in QuickJS 2026.
const TAG_BIG_INT_2026: i32 = -9;
const TAG_FUNCTION_BYTECODE: i32 = -2;
const TAG_OBJECT: i32 = -1;
const TAG_INT: i32 = 0;
const TAG_BOOL: i32 = 1;
const TAG_NULL: i32 = 2;
const TAG_UNDEFINED: i32 = 3;
const TAG_FLOAT64: i32 = 7;
/// QuickJS 2026 `JS_TAG_SHORT_BIG_INT` (as returned by `value_at`).
const TAG_SHORT_BIG_INT: i32 = 1007;

/// A runtime found in the image (one per Frida script).
struct Runtime {
    atom_array: u64,
    atom_size: u32,
    flavor: Flavor,
    /// The stock numbers of the built-in atoms, when they are in another
    /// order or a modified QuickJS has more of them.
    order: Option<Vec<u32>>,
    /// The atoms `order` moved past the stock table: number given, number in
    /// memory.
    added: HashMap<u32, u32>,
}

impl Runtime {
    /// Where an atom that `order` numbered (not a stock one) is in memory.
    fn in_memory(&self, x: u32) -> u32 {
        self.added.get(&x).copied().unwrap_or(x)
    }
}

/// A function object as read from memory, before the tree is built.
struct RawFunc {
    func: Function,
    rt: u64,
    /// Constant pool slots that hold child functions (by address).
    children: Vec<(usize, u64)>,
    /// Constant pool values that could not be rebuilt.
    lost: usize,
}

/// What a module imports and exports: see [`Module`].
#[derive(Default)]
struct Links {
    req_modules: Vec<u32>,
    exports: Vec<ExportEntry>,
    star_exports: Vec<i32>,
    imports: Vec<ImportEntry>,
}

impl Links {
    /// Change every atom number.
    fn each_atom(&mut self, change: &mut dyn FnMut(&mut u32)) {
        let exports = self.exports.iter_mut().flat_map(|e| [&mut e.local_name, &mut e.export_name]);
        let imports = self.imports.iter_mut().map(|i| &mut i.import_name);
        self.req_modules.iter_mut().chain(exports).chain(imports).for_each(change);
    }

    fn names(&self) -> usize {
        self.req_modules.len() + self.exports.len() + self.star_exports.len() + self.imports.len()
    }
}

/// What was recovered from one runtime.
pub struct Recovered {
    /// Source file name (from the debug information), or empty.
    pub file: String,
    /// Address of the root function.
    pub addr: u64,
    /// True when the script's top-level function is still alive; otherwise
    /// the program holds the surviving functions under a synthetic one.
    pub complete: bool,
    pub program: Program,
    /// Constant pool values that could not be rebuilt (objects, big
    /// numbers): they are replaced by `undefined`.
    pub lost_values: usize,
    /// Functions whose byte code cannot be read: see [`Function::unreadable`].
    pub unreadable: usize,
    /// Globals the synthetic top level assigns the functions to.
    pub names: Vec<String>,
}

pub struct Scan {
    pub ptr: u64,
    pub functions: usize,
    pub runtimes: usize,
    pub programs: Vec<Recovered>,
}

/// An array object.
struct Array {
    len: u64,
    /// The properties after the length.
    rest: u64,
    /// Where the pointer to the elements of a fast array is.
    fast: Option<u64>,
}

struct Reader<'a> {
    img: &'a Image,
    l: Layout,
    runtimes: HashMap<u64, Option<Runtime>>,
    /// How many bytes may still be copied from the image: any number of
    /// (false) objects can share what they point to.
    left: Cell<u64>,
}

/// How much may be copied from an image of `len` bytes.  Real ones need far
/// less: a dump of more than a gigabyte, a few megabytes.
fn most_copied(len: u64) -> u64 {
    (8 * len + (1 << 26)).min(1 << 29)
}

impl<'a> Reader<'a> {
    fn new(img: &'a Image, q2026: bool, msvc: bool) -> Reader<'a> {
        let left = most_copied(img.data.len() as u64);
        Reader { img, l: Layout::new(img.ptr, q2026, msvc), runtimes: HashMap::new(), left: Cell::new(left) }
    }

    /// Take `n` bytes from what may be copied.
    fn copy(&self, n: u64) -> Option<()> {
        self.left.set(self.left.get().checked_sub(n)?);
        Some(())
    }

    /// Every function object of the image, by address.
    fn functions(&mut self) -> HashMap<u64, RawFunc> {
        let mut raw = HashMap::new();
        let img = self.img;
        for s in img.segs.iter().filter(|s| s.writable) {
            let Some(memory) = img.slice(s.addr, s.len) else { continue };
            for off in (0..(s.len + 1).saturating_sub(self.l.size)).step_by(8) {
                // (most of the memory is something else: look at it once)
                if self.l.gc_type_at(memory, off) != Some(GC_FUNCTION_BYTECODE) {
                    continue;
                }
                let a = s.addr + off;
                if let Some(f) = self.probe(a).and_then(|rt| self.read_func(a, rt)) {
                    raw.insert(a, f);
                }
            }
        }
        raw
    }

    /// The runtime of a context, if its atom array is recognised.
    fn runtime(&mut self, rt: u64) -> Option<&Runtime> {
        if !self.runtimes.contains_key(&rt) {
            let r = self.read_runtime(rt);
            self.runtimes.insert(rt, r);
        }
        self.runtimes.get(&rt).and_then(|r| r.as_ref())
    }

    /// The runtime at `rt`: its atom table is where QuickJS has it, or a
    /// modified QuickJS moved it.
    fn read_runtime(&self, rt: u64) -> Option<Runtime> {
        /// Size of `JSRuntime` up to the table, at most.
        const REACH: u64 = 0x600;
        let img = self.img;
        let (size, array) = (img.u32(rt + self.l.rt_atom_size), rt + self.l.rt_atom_array);
        size.and_then(|size| self.atom_table(size, array)).or_else(|| {
            // before the table: its size, the first free atom, the hash table
            let before = 2 * self.l.p;
            (before + 4..REACH).step_by(4).filter(|at| (rt + at) % self.l.p == 0).find_map(|at| {
                let at = rt + at;
                self.atom_table(img.u32(at - before - 4)?.max(img.u32(at - before)?), at)
            })
        })
    }

    /// The runtime that has `atom_size` atoms, and the address of their table
    /// at `array`.
    fn atom_table(&self, atom_size: u32, array: u64) -> Option<Runtime> {
        /// Built-in atoms a modified QuickJS adds, at most.
        const MOST_ADDED: u32 = 256;
        if atom_size < 100 || atom_size as usize > super::value::MAX_ATOMS * 4 {
            return None;
        }
        let atom_array = self.img.ptr(array)?;
        let entry = |i: u32| -> Option<JsString> { self.atom_entry(atom_array, i) };
        let first = entry(1)?;
        // The built-in atoms identify the release (and Frida's extra one).
        let flavors: &[Flavor] = if self.l.q2026 {
            &[Flavor::Frida2026, Flavor::Vanilla2026]
        } else {
            &[
                Flavor::Frida,
                Flavor::Vanilla,
                Flavor::OldFrida,
                Flavor::OldVanilla,
                Flavor::Frida2020_09,
                Flavor::Vanilla2020_09,
            ]
        };
        let enough = |ok: usize, t: &[&str]| ok * 100 >= (t.len() - 1) * 98;
        let mut best: Option<(usize, Flavor)> = None;
        let mut better = |ok: usize, fl: Flavor| {
            if enough(ok, fl.table()) && best.map_or(true, |(b, _)| ok > b) {
                best = Some((ok, fl));
            }
            best
        };
        let fits = || flavors.iter().copied().filter(|fl| atom_size >= fl.table().len() as u32);
        if first.eq_str("null") {
            for fl in fits() {
                let t = fl.table();
                better((1..t.len()).filter(|&i| entry(i as u32).is_some_and(|s| s.eq_str(t[i]))).count(), fl);
            }
        }
        // (a name that another one replaces tells of a modified QuickJS; one
        // that cannot be read, of a partial dump)
        let intact = |fl: Flavor| (1..).zip(&fl.table()[1..]).all(|(i, s)| entry(i).map_or(true, |e| e.eq_str(s)));
        if let Some((_, flavor)) = better(0, flavors[0]).filter(|(_, fl)| intact(*fl)) {
            return Some(Runtime { atom_array, atom_size, flavor, order: None, added: HashMap::new() });
        }
        // the same names in another order
        if !fits().any(|fl| fl.table()[1..].iter().any(|s| first.eq_str(s))) {
            return None;
        }
        // (a modified QuickJS may have some of its own between them)
        let last = |fl: Flavor| atom_size.min(fl.table().len() as u32 + MOST_ADDED);
        let names: Vec<Option<String>> =
            (0..fits().map(last).max()?).map(|i| entry(i).filter(|_| i != 0).map(|s| s.to_string_lossy())).collect();
        // in-memory number -> stock number; two atoms can have the same name
        let stock = |fl: Flavor| -> Vec<Option<u32>> {
            let mut known: HashMap<&str, Vec<u32>> = HashMap::new();
            for (i, s) in fl.table().iter().enumerate().skip(1).rev() {
                known.entry(s).or_default().push(i as u32);
            }
            names[..last(fl) as usize].iter().map(|n| known.get_mut(n.as_deref()?)?.pop()).collect()
        };
        // (of two tables with all their names here, the longer one)
        let (.., flavor, mut found) = fits()
            .map(|fl| (stock(fl), fl))
            .map(|(names, fl)| (names.iter().flatten().count(), fl, names))
            .filter(|(ok, fl, _)| enough(*ok, fl.table()))
            .min_by_key(|(ok, fl, _)| (fl.table().len() - 1 - ok, std::cmp::Reverse(*ok)))?;
        // (also the script's own atoms that have numbers of the stock table)
        found.truncate((found.iter().rposition(|n| n.is_some())? + 1).max(flavor.table().len()));
        // The others follow the stock table, in the numbers this frees; when
        // stock names are missing too, those are not enough.
        let mut free = (flavor.table().len() as u32..found.len() as u32).chain(atom_size..);
        let mut added = HashMap::new();
        let order = (0u32..)
            .zip(found)
            .map(|(i, n)| match n {
                Some(n) => n,
                None if i == 0 => 0, // no atom
                None => {
                    let n = free.next().unwrap_or(i);
                    added.insert(n, i);
                    n
                }
            })
            .collect();
        Some(Runtime { atom_array, atom_size, flavor, order: Some(order), added })
    }

    /// Atom `i` of an atom array: a `JSString`, unless the slot is free.
    fn atom_entry(&self, array: u64, i: u32) -> Option<JsString> {
        let p = self.img.ptr(array + u64::from(i) * self.l.p)?;
        if p == 0 || p & 1 != 0 {
            return None;
        }
        self.string(p)
    }

    fn string(&self, p: u64) -> Option<JsString> {
        // the length word follows the reference count, which QuickJS 2026
        // moved into the allocator header
        let w = self.img.u32(p + self.l.str_len)?;
        let wide = match self.l.str_wide {
            None => w >> 31 != 0,
            // bit 0 of its own byte; the rest is padding, not cleared
            Some(at) => self.img.u8(p + at)? & 1 != 0,
        };
        let chars = p + self.l.str_chars;
        let len = u64::from(w & 0x7fff_ffff);
        if len as usize > MAX_STRING_LEN {
            return None;
        }
        self.copy(len + 16)?;
        if wide {
            let b = self.img.slice(chars, len * 2)?;
            Some(JsString::from_utf16(b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()))
        } else {
            Some(JsString::from_latin1(self.img.slice(chars, len)?))
        }
    }

    /// Cheap test, then a full structural check, of a function object at
    /// `a`.  Returns its runtime.
    fn probe(&mut self, a: u64) -> Option<u64> {
        let img = self.img;
        let l = &self.l;
        if l.gc_type(img, a)? != GC_FUNCTION_BYTECODE {
            return None;
        }
        let rc = l.ref_count(img, a)?;
        if !(1..=1 << 24).contains(&rc) || img.u8(a + l.js_mode)? > 7 {
            return None;
        }
        let (next, prev) = (img.ptr(a + l.link())?, img.ptr(a + l.link() + l.p)?);
        if next == 0 || prev == 0 || next % l.p != 0 || prev % l.p != 0 {
            return None;
        }
        let bc_len = u64::from(img.u32(a + l.bc_len)?);
        if bc_len == 0 || bc_len as usize > MAX_BYTECODE_LEN || !img.readable(img.ptr(a + l.bc_buf)?, bc_len) {
            return None;
        }
        let locals = u64::from(img.u16(a + l.arg_count)?) + u64::from(img.u16(a + l.arg_count + 2)?);
        // (a stripped function has locals but no table of them)
        let vardefs = img.ptr(a + l.vardefs)?;
        if locals > 0 && vardefs != 0 && !img.readable(vardefs, locals * l.vardef_size) {
            return None;
        }
        let cv = u64::from(img.u32(a + l.closure_var_count)?);
        if cv > 0xffff || (cv > 0 && !img.readable(img.ptr(a + l.closure_var)?, cv * 8)) {
            return None;
        }
        let cp = u64::from(img.u32(a + l.cpool_count)?);
        if cp as usize > MAX_CPOOL || (cp > 0 && !img.readable(img.ptr(a + l.cpool)?, cp * l.value_size)) {
            return None;
        }
        let ctx = img.ptr(a + l.realm)?;
        if l.gc_type(img, ctx)? != GC_JS_CONTEXT {
            return None;
        }
        let rt = img.ptr(ctx + l.ctx_rt)?;
        self.runtime(rt)?;
        Some(rt)
    }

    fn read_func(&mut self, a: u64, rt: u64) -> Option<RawFunc> {
        let img = self.img;
        let l = &self.l;
        let js_mode = img.u8(a + l.js_mode)?;
        let f1 = img.u8(a + l.js_mode + 1)?;
        let f2 = img.u8(a + l.js_mode + 2)?;
        let bit = |b: u8, n: u32| (b >> n) & 1 != 0;
        let flags = FuncFlags {
            has_prototype: bit(f1, 0),
            has_simple_parameter_list: bit(f1, 1),
            is_derived_class_constructor: bit(f1, 2),
            need_home_object: bit(f1, 3),
            func_kind: (f1 >> 4) & 3,
            new_target_allowed: bit(f1, 6),
            super_call_allowed: bit(f1, 7),
            super_allowed: bit(f2, 0),
            arguments_allowed: bit(f2, 1),
            has_debug: bit(f2, 2),
        };
        let bc_len = u64::from(img.u32(a + l.bc_len)?);
        let arg_count = img.u16(a + l.arg_count)?;
        let var_count = img.u16(a + l.arg_count + 2)?;
        let lists = [u64::from(arg_count) + u64::from(var_count), u64::from(img.u32(a + l.closure_var_count)?)];
        let constants = u64::from(img.u32(a + l.cpool_count)?);
        self.copy(bc_len + lists[0] * l.vardef_size + lists[1] * 8 + constants * l.value_size)?;
        let bytecode = img.slice(img.ptr(a + l.bc_buf)?, bc_len)?.to_vec();
        let early = self.runtimes.get(&rt)?.as_ref()?.flavor.era() == Era::Q2020_09;
        let mut vardefs = Vec::new();
        let [locals, cv] = lists;
        let base = img.ptr(a + l.vardefs)?;
        if locals > 0 && base != 0 {
            for k in 0..locals {
                if l.q2026 {
                    let v = base + k * 12;
                    let b = img.u8(v + 8)?;
                    vardefs.push(VarDef {
                        name: img.u32(v)?,
                        scope_level: i32::from(bit(b, 3)),
                        scope_next: img.u32(v + 4)? as i32,
                        is_const: bit(b, 0),
                        is_lexical: bit(b, 1),
                        is_captured: bit(b, 2),
                        // as the older layouts: see `fix_var_kinds`
                        var_kind: b,
                    });
                    continue;
                }
                let v = base + k * l.vardef_size;
                // QuickJS 2020-09-06 has `is_func_var` in bit 0
                let b = img.u8(v + 12)?;
                let (b, var_kind) = if early { (b >> 1, b) } else { (b, b) };
                vardefs.push(VarDef {
                    name: img.u32(v)?,
                    scope_level: img.u32(v + 4)? as i32,
                    scope_next: img.u32(v + 8)? as i32,
                    is_const: bit(b, 0),
                    is_lexical: bit(b, 1),
                    is_captured: bit(b, 2),
                    // the raw flag byte: see `fix_var_kinds`
                    var_kind,
                });
            }
        }
        let mut closure_vars = Vec::new();
        // Stock QuickJS 2026 declares `closure_type` as an enum bit-field:
        // MSVC gives it an int of its own, and the other fields follow
        // (Frida's fork made it a uint8_t)
        let wide_cv =
            l.q2026 && l.str_wide.is_some() && self.runtimes.get(&rt)?.as_ref()?.flavor == Flavor::Vanilla2026;
        if cv > 0 {
            let base = img.ptr(a + l.closure_var)?;
            for k in 0..cv {
                if wide_cv {
                    let v = base + k * 12;
                    let closure_type = img.u8(v)? & 7;
                    let b = img.u8(v + 4)?;
                    closure_vars.push(ClosureVar {
                        name: img.u32(v + 8)?,
                        var_idx: i32::from(img.u16(v + 6)?),
                        closure_type,
                        is_local: closure_type <= CLOSURE_ARG,
                        is_arg: closure_type == CLOSURE_ARG,
                        is_lexical: bit(b, 0),
                        is_const: bit(b, 1),
                        var_kind: (b >> 2) & 0xf,
                    });
                    continue;
                }
                let v = base + k * 8;
                let b = img.u8(v)?;
                if l.q2026 {
                    let closure_type = b & 7;
                    closure_vars.push(ClosureVar {
                        name: img.u32(v + 4)?,
                        var_idx: i32::from(img.u16(v + 2)?),
                        closure_type,
                        is_local: closure_type <= CLOSURE_ARG,
                        is_arg: closure_type == CLOSURE_ARG,
                        is_lexical: bit(b, 3),
                        is_const: bit(b, 4),
                        var_kind: img.u8(v + 1)? & 0xf,
                    });
                    continue;
                }
                closure_vars.push(ClosureVar {
                    name: img.u32(v + 4)?,
                    var_idx: i32::from(img.u16(v + 2)?),
                    closure_type: if !bit(b, 0) {
                        CLOSURE_REF
                    } else if bit(b, 1) {
                        CLOSURE_ARG
                    } else {
                        CLOSURE_LOCAL
                    },
                    is_local: bit(b, 0),
                    is_arg: bit(b, 1),
                    is_const: bit(b, 2),
                    is_lexical: bit(b, 3),
                    // (three bits in 2020-09-06, the rest is unused)
                    var_kind: (b >> 4) & if early { 7 } else { 0xf },
                });
            }
        }
        let mut debug = flags.has_debug.then(|| DebugInfo {
            filename: img.u32(a + l.filename).unwrap_or(0),
            line_num: if l.q2026 { 0 } else { img.u32(a + l.line_num).unwrap_or(0) as i32 },
            pc2line: Vec::new(),
            source: None,
        });
        let mut cpool = Vec::new();
        let mut children = Vec::new();
        let mut lost = 0;
        if constants > 0 {
            let base = img.ptr(a + l.cpool)?;
            for k in 0..constants {
                let (tag, payload) = self.value_at(base + k * l.value_size)?;
                let v = match tag {
                    TAG_INT => Value::Int32(payload as u32 as i32),
                    TAG_BOOL => Value::Bool(payload as u32 != 0),
                    TAG_NULL => Value::Null,
                    TAG_UNDEFINED => Value::Undefined,
                    TAG_FLOAT64 => Value::Float64(f64::from_bits(payload)),
                    TAG_STRING => match self.string(payload) {
                        Some(s) => Value::String(s),
                        None => {
                            lost += 1;
                            Value::Undefined
                        }
                    },
                    TAG_FUNCTION_BYTECODE => {
                        children.push((k as usize, payload));
                        Value::Undefined
                    }
                    TAG_SHORT_BIG_INT => {
                        let n = if l.p == 8 { payload as i64 } else { i64::from(payload as u32 as i32) };
                        Value::BigNum { kind: super::value::BigKind::Int, digits: n.to_string() }
                    }
                    TAG_OBJECT => self.template(payload).unwrap_or_else(|| {
                        lost += 1;
                        Value::Undefined
                    }),
                    _ => match self.big_int(tag, payload) {
                        Some(digits) => Value::BigNum { kind: super::value::BigKind::Int, digits },
                        None => {
                            lost += 1;
                            Value::Undefined
                        }
                    },
                };
                cpool.push(v);
            }
        }
        let mut name = img.u32(a + l.func_name)?;
        let order = &self.runtimes.get(&rt)?.as_ref()?.order;
        if order.is_some() {
            for x in [&mut name]
                .into_iter()
                .chain(vardefs.iter_mut().map(|v| &mut v.name))
                .chain(closure_vars.iter_mut().map(|v| &mut v.name))
                .chain(debug.iter_mut().map(|d| &mut d.filename))
            {
                *x = stock_atom(order, *x);
            }
        }
        Some(RawFunc {
            func: Function {
                flags,
                js_mode,
                name,
                arg_count,
                var_count,
                defined_arg_count: img.u16(a + l.arg_count + 4)?,
                stack_size: img.u16(a + l.arg_count + 6)?,
                vardefs,
                closure_vars,
                bytecode,
                debug,
                cpool,
                index: 0,
                dialect: Dialect::Vanilla,
                unreadable: false,
                clean: None,
            },
            rt,
            children,
            lost,
        })
    }

    /// The strings of a tagged template: an array with those the escapes make
    /// and, as `raw`, one with those written.
    fn template(&self, at: u64) -> Option<Value> {
        let items = self.array(at)?;
        // `raw` comes after the elements in one read from byte code, before
        // them in one that was compiled
        let size = self.l.value_size;
        let raw_at = |a: u64| self.value_at(a).and_then(|(tag, v)| (tag == TAG_OBJECT).then_some(v));
        let (raw, first) = match raw_at(items.rest) {
            Some(raw) => (raw, items.rest + size),
            None => (raw_at(items.rest + items.len * size)?, items.rest),
        };
        let raw = self.array(raw)?;
        let written = self.elements(&raw, raw.rest)?;
        let whole = items.len == raw.len && written.iter().all(|v| matches!(v, Value::String(_)));
        let items = self.elements(&items, first).filter(|_| whole)?;
        Some(Value::Template { items, raw: Box::new(Value::Array(written)) })
    }

    /// The words of writable memory that point into `range`, tagged or not:
    /// their addresses and the pointers.
    fn pointers<'b>(&'b self, range: RangeInclusive<u64>) -> impl Iterator<Item = (u64, u64)> + 'b {
        let (img, p) = (self.img, self.l.p);
        let segs = img.segs.iter().filter(|s| s.writable);
        let words =
            segs.filter_map(move |s| Some((s.addr..).step_by(p as usize).zip(words(img.slice(s.addr, s.len)?, p))));
        words.flatten().filter(move |(_, pointer)| range.contains(pointer))
    }

    /// What the modules whose top levels are among `tops` import and export,
    /// by the address of these.
    fn modules(&self, tops: &HashMap<u64, Flavor>) -> HashMap<u64, Links> {
        let mut found: HashMap<u64, Links> = HashMap::new();
        let range = |k: &mut dyn Iterator<Item = u64>| k.fold((u64::MAX, 0), |(a, b), x| (a.min(x), b.max(x)));
        let (first, last) = range(&mut tops.keys().copied());
        // a module has its top level, and a closure of it once it is linked
        let mut values: HashMap<(i32, u64), u64> = tops.keys().map(|f| ((TAG_FUNCTION_BYTECODE, *f), *f)).collect();
        // (32-bit ARM aligns what depends on the class to 8 bytes)
        let gaps = if self.l.p == 4 { &[0, 4][..] } else { &[0] };
        for (a, f) in self.pointers(first..=last).filter(|(_, f)| tops.contains_key(f)) {
            for object in gaps.iter().filter_map(|gap| a.checked_sub(self.l.obj_u + gap)) {
                if self.l.gc_type(self.img, object) == Some(GC_JS_OBJECT) {
                    values.insert((TAG_OBJECT, object), f);
                }
            }
        }
        let (first, last) = range(&mut values.keys().map(|v| v.1));
        for (a, _) in self.pointers(first..=last) {
            let Some(&f) = self.value_at(a).and_then(|v| values.get(&v)) else { continue };
            for gap in gaps {
                // (the values are aligned, what precedes them may not be)
                let end = a.checked_sub(self.l.value_size + gap);
                // (any zeros look like the tables of a module without names)
                if let Some(m) = end.and_then(|end| self.module(end, tops[&f].era())) {
                    if found.get(&f).map_or(true, |old| m.names() > old.names()) {
                        found.insert(f, m);
                    }
                }
            }
        }
        found
    }

    /// The four tables of a `JSModuleDef` that end at `end`.
    fn module(&self, end: u64, era: Era) -> Option<Links> {
        let (img, p) = (self.img, self.l.p);
        // a pointer, the count, the allocated size
        let table = |k: u64, entry: u64| {
            let at = end.checked_sub((4 - k) * (p + 8))?;
            let (start, count, size) = (img.ptr(at)?, u64::from(img.u32(at + p)?), u64::from(img.u32(at + p + 4)?));
            let fits =
                count <= size && size as usize <= MAX_CPOOL && (count == 0 || img.readable(start, count * entry));
            self.copy(if fits { count * entry } else { 0 })?;
            fits.then(|| (0..count).map(move |k| start + k * entry))
        };
        let attributes = era >= Era::Q2025_09;
        let requires = table(0, 2 * p + if attributes { self.l.value_size } else { 0 })?;
        let exports = table(1, if p == 8 { 32 } else { 20 })?;
        let stars = table(2, 4)?;
        // (`is_star` comes second)
        let more = if attributes { 4 } else { 0 };
        let imports = table(3, 12 + more)?;
        let number = |a: u64| img.u32(a).map(|v| v as i32);
        Some(Links {
            req_modules: requires.map(|a| img.u32(a)).collect::<Option<_>>()?,
            exports: exports
                .map(|a| {
                    let export_type = u8::try_from(img.u32(a + 2 * p)?).ok().filter(|t| *t < 2)?;
                    let local_name = if export_type == 0 { 0 } else { img.u32(a + 2 * p + 4)? };
                    let export_name = img.u32(a + 2 * p + 8)?;
                    Some(ExportEntry { export_type, var_idx: number(a)?, local_name, export_name })
                })
                .collect::<Option<_>>()?,
            star_exports: stars.map(number).collect::<Option<_>>()?,
            imports: imports
                .map(|a| {
                    let (import_name, req_module_idx) = (img.u32(a + 4 + more)?, number(a + 8 + more)?);
                    Some(ImportEntry { var_idx: number(a)?, import_name, req_module_idx })
                })
                .collect::<Option<_>>()?,
        })
    }

    /// The array object at `at`.
    fn array(&self, at: u64) -> Option<Array> {
        const CLASS_ARRAY: u16 = 2;
        let (img, l) = (self.img, &self.l);
        // (not under MSVC)
        if l.str_wide.is_some() || img.u16(at + l.obj_class)? != CLASS_ARRAY {
            return None;
        }
        // the first property is the length
        let properties = img.ptr(at + l.obj_prop)?;
        let (tag, len) = self.value_at(properties)?;
        if tag != TAG_INT || len == 0 || len as usize > MAX_CPOOL {
            return None;
        }
        let (flags, bit) = l.obj_fast;
        let fast = (img.u8(at + flags)? >> bit & 1 != 0).then_some(at + l.obj_u + l.p);
        Some(Array { len, rest: properties + l.value_size, fast })
    }

    /// The elements of an array of strings.  Constant ones are ordinary
    /// properties, from `first` on.
    fn elements(&self, a: &Array, first: u64) -> Option<Vec<Value>> {
        let item = |at: u64| match self.value_at(at)? {
            (TAG_STRING, s) => self.string(s).map(Value::String),
            (TAG_UNDEFINED, _) => Some(Value::Undefined),
            _ => None,
        };
        let all = |from: u64| (0..a.len).map(|k| item(from + k * self.l.value_size)).collect::<Option<Vec<_>>>();
        let Some(fast) = a.fast else { return all(first) };
        // (32-bit ARM aligns what depends on the class to 8 bytes)
        [0, 4].into_iter().find_map(|gap| all(self.img.ptr(fast + gap)?))
    }

    /// The digits of the `JSBigInt` at `at`.
    fn big_int(&self, tag: i32, at: u64) -> Option<String> {
        /// More limbs than a constant has.
        const MANY: u64 = 1 << 16;
        let (img, p) = (self.img, self.l.p);
        if self.l.q2026 {
            // two's complement after a length
            let len = u64::from(img.u32(at)?);
            if tag != TAG_BIG_INT_2026 || len == 0 || len > MANY {
                return None;
            }
            return Some(twos_complement_to_decimal(img.slice(at + p, len * p)?));
        }
        if tag != TAG_BIG_INT {
            return None;
        }
        // `bf_t`: context, sign, exponent, length, limbs of the fraction
        let num = at + p;
        let (sign, len) = (img.u32(num + p)?, img.ptr(num + 3 * p)?);
        if len == 0 {
            return Some("0".into());
        }
        let exponent = if p == 8 { img.u64(num + 2 * p)? as i64 } else { i64::from(img.u32(num + 2 * p)? as i32) };
        let bits = (len <= MANY).then_some(len * p * 8)? as i64;
        if sign > 1 || !(1..=bits + (1 << 20)).contains(&exponent) {
            return None;
        }
        let digits = bignum_to_decimal(img.slice(img.ptr(num + 4 * p)?, len * p)?, exponent - bits);
        Some(if sign == 1 { format!("-{digits}") } else { digits })
    }

    /// A `JSValue`: its tag and its payload (pointer, integer, or the bits
    /// of a double).
    fn value_at(&self, a: u64) -> Option<(i32, u64)> {
        let (first, float64) = (self.l.tag_first, self.l.tag_float64);
        // the tags of the release onto the older numbering used here
        let norm = |tag: i32| match tag {
            t if t == float64 => TAG_FLOAT64,
            7 if self.l.q2026 => TAG_SHORT_BIG_INT,
            t => t,
        };
        if self.l.p == 8 {
            let tag = self.img.u64(a + 8)? as i64 as i32;
            let u = self.img.u64(a)?;
            let u = if tag < 0 { u & 0x00ff_ffff_ffff_ffff } else { u };
            return Some((norm(tag), u));
        }
        // NaN boxing: the tag is the high word; doubles are offset so that
        // they never look like one of the other tags.
        let v = self.img.u64(a)?;
        let tag = (v >> 32) as i32;
        if (tag.wrapping_sub(first) as u32) >= (float64 - first) as u32 {
            let addend = (0x7ff8_0000 - i64::from(first) + 1) as u64; // JS_FLOAT64_TAG_ADDEND
            return Some((TAG_FLOAT64, v.wrapping_add(addend << 32)));
        }
        Some((norm(tag), v & 0xffff_ffff))
    }
}

/// The words of `memory`, as pointers of `p` bytes without a tag.
fn words(memory: &[u8], p: u64) -> impl Iterator<Item = u64> + '_ {
    memory.chunks_exact(p as usize).map(|w| match w.try_into() {
        Ok(w) => u64::from_le_bytes(w) & 0x00ff_ffff_ffff_ffff,
        Err(_) => u64::from(u32::from_le_bytes(w.try_into().unwrap())),
    })
}

/// `JSVarDef` gained `is_static_private` (before `var_kind`) during the
/// 2024 cycle, and Frida's builds do not follow the releases exactly: the
/// position of `var_kind` is read from the data.  With the newer layout bit
/// 3 marks a static private name (`#x`); on any other name it can only be
/// the low bit of `var_kind`.
fn var_kind_shift(funcs: &[&Function], atoms: &AtomTable) -> u8 {
    let old = funcs
        .iter()
        .flat_map(|f| f.vardefs.iter())
        .any(|v| v.var_kind & 8 != 0 && !atoms.text(v.name).starts_with('#'));
    if old {
        3
    } else {
        4
    }
}

fn fix_var_kinds(f: &mut Function, shift: u8) {
    for v in &mut f.vardefs {
        v.var_kind = (v.var_kind >> shift) & 0xf;
    }
    for c in &mut f.cpool {
        if let Value::Function(c) = c {
            fix_var_kinds(c, shift);
        }
    }
}

/// How many operands of `f` are out of bounds when its byte code is read
/// with `d`.
fn operand_errors(d: Dialect, f: &Function, atom_ok: &dyn Fn(u32) -> bool) -> usize {
    let bc = &f.bytecode;
    let rd16 = |p: usize| u32::from(u16::from_le_bytes([bc[p], bc[p + 1]]));
    let rd32 = |p: usize| u32::from_le_bytes(bc[p..p + 4].try_into().unwrap());
    let (vars, args) = (u32::from(f.var_count), u32::from(f.arg_count));
    let (refs, consts) = (f.closure_vars.len() as u32, f.cpool.len() as u32);
    let mut errors = 0;
    let mut pc = 0;
    while pc < bc.len() {
        let info = d.info(bc[pc]);
        if info.size == 0 || pc + info.size as usize > bc.len() {
            return errors + 10;
        }
        let bad = match info.fmt {
            Fmt::loc8 => u32::from(bc[pc + 1]) >= vars,
            Fmt::loc => rd16(pc + 1) >= vars,
            Fmt::arg => rd16(pc + 1) >= args,
            Fmt::var_ref => rd16(pc + 1) >= refs,
            Fmt::const8 => u32::from(bc[pc + 1]) >= consts,
            Fmt::const_ => rd32(pc + 1) >= consts,
            Fmt::atom | Fmt::atom_u8 | Fmt::atom_u16 | Fmt::atom_label_u8 | Fmt::atom_label_u16 => {
                !atom_ok(rd32(pc + 1))
            }
            _ => false,
        };
        let bad_target =
            super::opcodes::label_target(info, bc, pc, false).is_some_and(|t| t < 0 || t as usize >= bc.len());
        errors += usize::from(bad) + usize::from(bad_target);
        pc += info.size as usize;
    }
    errors
}

/// Does the byte code of `f` read as code with `d`?  Every operand is in
/// range, no value is taken from an empty stack and the last instruction does
/// not fall through.  (Atoms do not count: a function can outlive the ones
/// that a partial dump lost.)
fn is_code(d: Dialect, f: &Function) -> bool {
    let (bc, mut pc, mut last) = (&f.bytecode, 0, "");
    // values on the stack, up to the first jump that is always taken
    let mut depth = Some(0i32);
    while pc < bc.len() {
        let info = d.info(bc[pc]);
        last = info.name;
        if let Some(n) = depth {
            if n < i32::from(info.n_pop) {
                return false;
            }
            let leaves = last.starts_with("goto") || last.starts_with("return") || last.starts_with("throw");
            depth = (!leaves).then_some(n - i32::from(info.n_pop) + i32::from(info.n_push));
        }
        pc += (info.size as usize).max(1);
    }
    let ends = [
        "return",
        "return_undef",
        "return_async",
        "throw",
        "throw_error",
        "throw_var",
        "ret",
        "tail_call",
        "tail_call_method",
    ];
    (ends.contains(&last) || last.starts_with("goto")) && operand_errors(d, f, &|_| true) == 0
}

fn count_unreadable(v: &Value) -> usize {
    let f = match v {
        Value::Function(f) => f,
        Value::Module(m) => &m.func,
        _ => return 0,
    };
    usize::from(f.unreadable) + f.cpool.iter().map(count_unreadable).sum::<usize>()
}

/// Every atom number a function refers to.
fn atoms_of(f: &Function, d: Dialect, out: &mut HashSet<u32>) {
    out.insert(f.name);
    out.extend(f.vardefs.iter().map(|v| v.name));
    out.extend(f.closure_vars.iter().map(|v| v.name));
    if let Some(dbg) = &f.debug {
        out.insert(dbg.filename);
    }
    if f.unreadable {
        return;
    }
    let bc = &f.bytecode;
    let mut pc = 0;
    while pc < bc.len() {
        let info = d.info(bc[pc]);
        if info.size == 0 || pc + info.size as usize > bc.len() {
            break;
        }
        if matches!(info.fmt, Fmt::atom | Fmt::atom_u8 | Fmt::atom_u16 | Fmt::atom_label_u8 | Fmt::atom_label_u16) {
            out.insert(u32::from_le_bytes(bc[pc + 1..pc + 5].try_into().unwrap()));
        }
        pc += info.size as usize;
    }
}

/// Identity of a function, whatever program or runtime (each numbers the
/// atoms its own way) it was read from.  Those of the functions in it are
/// part of it, and are added to `all`.
fn fingerprint(f: &Function, d: Dialect, atoms: &AtomTable, all: &mut HashSet<u64>) -> u64 {
    let mut h = DefaultHasher::new();
    (atoms.text(f.name), f.arg_count, f.defined_arg_count, f.flags.func_kind).hash(&mut h);
    let bc = &f.bytecode;
    let mut pc = 0;
    while pc < bc.len() {
        let info = d.info(bc[pc]);
        let end = pc + info.size as usize;
        if info.size == 0 || end > bc.len() {
            bc[pc..].hash(&mut h);
            break;
        }
        info.name.hash(&mut h);
        let mut operands = pc + 1;
        if matches!(info.fmt, Fmt::atom | Fmt::atom_u8 | Fmt::atom_u16 | Fmt::atom_label_u8 | Fmt::atom_label_u16) {
            atoms.text(u32::from_le_bytes(bc[pc + 1..pc + 5].try_into().unwrap())).hash(&mut h);
            operands += 4;
        }
        bc[operands..end].hash(&mut h);
        pc = end;
    }
    for v in &f.cpool {
        match v {
            Value::Function(c) => fingerprint(c, d, atoms, all).hash(&mut h),
            Value::Null | Value::Bool(_) | Value::Int32(_) | Value::Float64(_) | Value::String(_) => {
                format!("{v:?}").hash(&mut h)
            }
            // not always recovered from memory
            _ => 0u8.hash(&mut h),
        }
    }
    let id = h.finish();
    all.insert(id);
    id
}

/// The identities of every function of a serialised program, for
/// [`recover_unknown`].
pub fn fingerprints(prog: &Program) -> HashSet<u64> {
    let mut all = HashSet::new();
    if !prog.big_endian {
        for v in &prog.values {
            let f = match v {
                Value::Function(f) => f,
                Value::Module(m) => &m.func,
                _ => continue,
            };
            fingerprint(f, f.dialect, &prog.atoms, &mut all);
        }
    }
    all
}

/// Build the tree under `a` (children are moved out of `raw`).
fn build(a: u64, raw: &mut HashMap<u64, RawFunc>, lost: &mut usize, depth: usize) -> Option<Function> {
    if depth > super::value::MAX_DEPTH {
        return None;
    }
    let RawFunc { mut func, children, lost: l, .. } = raw.remove(&a)?;
    *lost += l;
    for (slot, c) in children {
        if let Some(child) = build(c, raw, lost, depth + 1) {
            func.cpool[slot] = Value::Function(Box::new(child));
        }
    }
    Some(func)
}

fn number(f: &mut Function, next: &mut usize) {
    for v in &mut f.cpool {
        if let Value::Function(c) = v {
            number(c, next);
        }
    }
    *next += 1;
    f.index = *next;
}

fn set_dialect(f: &mut Function, d: Dialect) {
    f.dialect = d;
    for v in &mut f.cpool {
        if let Value::Function(c) = v {
            set_dialect(c, d);
        }
    }
}

/// A top-level function in place of one that was freed: it binds each
/// surviving function to a global (`fclosure k; put_var name`), named after
/// the function and its address.
fn synthetic_root(funcs: Vec<(u64, Function)>, atoms: &mut AtomTable, d: Dialect) -> Function {
    let mut bc = Vec::new();
    // QuickJS 2026 names a global through a closure variable
    let by_ref = d.era() == Era::Q2026;
    let mut closure_vars = Vec::new();
    let op = |n: &str| super::opcodes::opcode_of(d, n);
    for (k, (addr, f)) in funcs.iter().enumerate() {
        let own = if f.name == 0 { String::new() } else { atoms.text(f.name) };
        let ident = |s: &str| {
            !s.is_empty()
                && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
                && !s.starts_with(|c: char| c.is_ascii_digit())
        };
        let base = if ident(&own) { own } else { "fn".into() };
        let atom = atoms.first_atom + atoms.user.len() as u32;
        atoms.user.push(JsString::from_str(&format!("{base}_{addr:x}")));
        bc.push(op("fclosure"));
        bc.extend_from_slice(&(k as u32).to_le_bytes());
        bc.push(op("put_var"));
        if by_ref {
            bc.extend_from_slice(&(closure_vars.len() as u16).to_le_bytes());
            closure_vars.push(ClosureVar {
                name: atom,
                var_idx: 0,
                closure_type: super::value::CLOSURE_GLOBAL,
                is_local: false,
                is_arg: false,
                is_const: false,
                is_lexical: false,
                var_kind: 0,
            });
        } else {
            bc.extend_from_slice(&atom.to_le_bytes());
        }
    }
    bc.push(op("return_undef"));
    // (a module, or a script that is strict as a whole)
    let strict = !funcs.is_empty() && funcs.iter().all(|(_, f)| f.js_mode & 1 != 0);
    Function {
        flags: FuncFlags::default(),
        js_mode: u8::from(strict),
        name: 0,
        arg_count: 0,
        var_count: 0,
        defined_arg_count: 0,
        stack_size: 1,
        vardefs: Vec::new(),
        closure_vars,
        bytecode: bc,
        debug: None,
        cpool: funcs.into_iter().map(|(_, f)| Value::Function(Box::new(f))).collect(),
        index: 0,
        dialect: d,
        unreadable: false,
        clean: None,
    }
}

/// The layouts to try: QuickJS 2024 and earlier, then 2026, each as built by
/// GCC/Clang (Linux, Android, macOS) and by MSVC (the Windows gadgets).
const LAYOUTS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

/// Is `file` part of Frida's own runtime?
pub fn is_frida_runtime(file: &str) -> bool {
    let f = file.trim_start_matches('/');
    f.starts_with('_') || f.starts_with("frida/")
}

/// Is `f`, called `name`, the top level of a script or module?  Stripped
/// ones have no name, but unlike functions no parameter list either.
fn is_top_level(f: &Function, name: &str) -> bool {
    let unnamed = || (f.name == 0 || name.is_empty()) && !f.flags.has_simple_parameter_list && !f.flags.has_prototype;
    f.arg_count == 0 && (name == "<eval>" || unnamed())
}

/// A module's top level starts with `if (this) return;` to only create its
/// functions first, and owns its variables.
fn is_module(f: &Function) -> bool {
    is_module_code(f, f.dialect)
}

fn owns_variables(f: &Function) -> bool {
    f.closure_vars.iter().any(|v| v.is_local || v.closure_type == CLOSURE_MODULE_DECL)
}

fn is_module_code(f: &Function, d: Dialect) -> bool {
    let is = |pc: usize, names: &[&str]| f.bytecode.get(pc).is_some_and(|&b| names.contains(&d.info(b).name));
    is(0, &["push_this"]) && is(1, &["if_false", "if_false8"]) && owns_variables(f)
}

/// The code of scripts (not Frida's own) in an image.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TopLevels {
    /// A QuickJS runtime is running.
    pub started: bool,
    pub functions: usize,
    /// Top levels not freed yet, by a hash of their byte code.
    pub live: HashSet<u64>,
}

pub fn top_levels(img: &Image) -> TopLevels {
    let mut found = TopLevels::default();
    for (q2026, msvc) in LAYOUTS {
        let mut r = Reader::new(img, q2026, msvc);
        let raw = r.functions();
        if raw.is_empty() {
            continue;
        }
        found.started = true;
        for f in raw.values() {
            let Some(runtime) = r.runtimes.get(&f.rt).and_then(|x| x.as_ref()) else { continue };
            let (array, table) = (runtime.atom_array, runtime.flavor.table());
            let text = |atom: u32| match table.get(atom as usize) {
                Some(s) => s.to_string(),
                None => r.atom_entry(array, runtime.in_memory(atom)).map_or(String::new(), |s| s.to_string_lossy()),
            };
            if f.func.debug.as_ref().is_some_and(|d| is_frida_runtime(&text(d.filename))) {
                continue;
            }
            found.functions += 1;
            if is_top_level(&f.func, &text(f.func.name)) {
                let mut h = DefaultHasher::new();
                f.func.bytecode.hash(&mut h);
                found.live.insert(h.finish());
            }
        }
        break;
    }
    found
}

/// Rebuild the scripts of several images of one process, without the
/// functions identified by `known` and without repeating any.
pub fn recover_all(images: &[Image], known: &HashSet<u64>) -> Scan {
    let mut known = known.clone();
    let mut all = Scan { ptr: 4, functions: 0, runtimes: 0, programs: Vec::new() };
    for img in images {
        let scan = recover_unknown(img, &known);
        for p in &scan.programs {
            known.extend(fingerprints(&p.program));
        }
        (all.ptr, all.functions, all.runtimes) = (scan.ptr, all.functions.max(scan.functions), scan.runtimes);
        all.programs.extend(scan.programs);
    }
    // Frida's runtime is in every image, each time with less left
    let mut frida = false;
    all.programs.retain(|p| !is_frida_runtime(&p.file) || !std::mem::replace(&mut frida, true));
    all
}

/// Find every function object in `img` and rebuild one program per script.
pub fn recover(img: &Image) -> Scan {
    recover_unknown(img, &HashSet::new())
}

/// [`recover`], without the functions identified by `known`.
pub fn recover_unknown(img: &Image, known: &HashSet<u64>) -> Scan {
    let mut last = None;
    for (q2026, msvc) in LAYOUTS {
        let scan = recover_with(img, q2026, msvc, known);
        if scan.functions > 0 {
            return scan;
        }
        last = Some(scan);
    }
    last.unwrap()
}

/// The stock number of atom `x`, see [`Runtime::order`].
fn stock_atom(order: &Option<Vec<u32>>, x: u32) -> u32 {
    order.as_ref().and_then(|o| o.get(x as usize)).copied().unwrap_or(x)
}

/// Change every atom number in `code`.
fn renumber_atoms(code: &mut [u8], dialect: Dialect, change: &mut dyn FnMut(&mut u32)) {
    let mut pc = 0;
    while let Some(info) = code.get(pc).map(|op| dialect.info(*op)).filter(|i| i.size > 0) {
        if matches!(info.fmt, Fmt::atom | Fmt::atom_u8 | Fmt::atom_u16 | Fmt::atom_label_u8 | Fmt::atom_label_u16) {
            let Some(atom) = code.get_mut(pc + 1..pc + 5) else { return };
            let mut x = u32::from_le_bytes([atom[0], atom[1], atom[2], atom[3]]);
            change(&mut x);
            atom.copy_from_slice(&x.to_le_bytes());
        }
        pc += usize::from(info.size);
    }
}

/// Change every atom number of `f` and the functions in it.
fn each_atom(f: &mut Function, d: Dialect, change: &mut dyn FnMut(&mut u32)) {
    change(&mut f.name);
    f.vardefs.iter_mut().for_each(|v| change(&mut v.name));
    f.closure_vars.iter_mut().for_each(|v| change(&mut v.name));
    f.debug.iter_mut().for_each(|d| change(&mut d.filename));
    if !f.unreadable {
        renumber_atoms(&mut f.bytecode, d, change);
    }
    for c in &mut f.cpool {
        if let Value::Function(c) = c {
            each_atom(c, d, change);
        }
    }
}

fn recover_with(img: &Image, q2026: bool, msvc: bool, known: &HashSet<u64>) -> Scan {
    let mut r = Reader::new(img, q2026, msvc);
    let mut raw = r.functions();
    if let Some(n) = &img.numbering {
        for f in raw.values_mut() {
            // (code that is not the gadget's stays as it is: unreadable)
            let _ = n.apply(&mut f.func.bytecode);
        }
    }
    let found: HashSet<u64> = raw.keys().copied().collect();
    let functions = found.len();
    let referenced: HashSet<u64> =
        raw.values().flat_map(|f| f.children.iter().map(|c| c.1)).filter(|c| found.contains(c)).collect();

    // per runtime: the opcode numbering that decodes best
    let mut by_rt: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (&a, f) in &raw {
        by_rt.entry(f.rt).or_default().push(a);
    }
    let mut programs = Vec::new();
    for (rt, mut addrs) in by_rt {
        addrs.sort_unstable();
        let Some(runtime) = r.runtime(rt) else { continue };
        let flavor = runtime.flavor;
        let (array, size) = (runtime.atom_array, runtime.atom_size);
        let order = runtime.order.clone();
        let added = runtime.added.clone();
        // Live functions carry their own bounds: the numbering whose
        // operands all fit (atoms that exist, locals, constants and jump
        // targets in range) is the right one; ties go to the stock one.
        let cands = flavor.candidates();
        let first = flavor.first_atom();
        let atom_ok = |x: u32| x & ATOM_TAG_INT != 0 || x < first || (x < size && r.atom_entry(array, x).is_some());
        let errors = |d: Dialect| addrs.iter().map(|a| operand_errors(d, &raw[a].func, &atom_ok)).sum::<usize>();
        let score = |d: Dialect| addrs.iter().map(|a| score_walk(d, &raw[a].func.bytecode, false) as i64).sum::<i64>();
        let dialect = (0..cands.len())
            .min_by_key(|&k| (errors(cands[k]), -score(cands[k]), k))
            .map_or(Dialect::Vanilla, |k| cands[k]);

        for a in &addrs {
            let raw = raw.get_mut(a).unwrap();
            raw.func.unreadable = !is_code(dialect, &raw.func);
            if order.is_some() && !raw.func.unreadable {
                renumber_atoms(&mut raw.func.bytecode, dialect, &mut |x| *x = stock_atom(&order, *x));
            }
        }

        // (nothing in the code of a module of 2020 tells that it is one)
        let maybe = |f| is_module_code(f, dialect) || (flavor.era() == Era::Q2020_09 && owns_variables(f));
        let tops = addrs.iter().filter(|a| !referenced.contains(a) && maybe(&raw[a].func));
        let mut modules = r.modules(&tops.map(|a| (*a, flavor)).collect());
        for m in modules.values_mut().filter(|_| order.is_some()) {
            m.each_atom(&mut |x| *x = stock_atom(&order, *x));
        }

        // (an atom without a place in the image has no name)
        let size = size.min(u32::try_from(img.data.len() as u64 / r.l.p).unwrap_or(u32::MAX));
        // the atoms of this runtime that its functions use
        let mut used = HashSet::new();
        for a in &addrs {
            atoms_of(&raw[a].func, dialect, &mut used);
        }
        for m in modules.values() {
            used.extend(&m.req_modules);
            used.extend(m.exports.iter().flat_map(|e| [e.local_name, e.export_name]));
            used.extend(m.imports.iter().map(|i| i.import_name));
        }
        let size = added.keys().map(|n| n + 1).max().map_or(size, |n| n.max(size));
        let max = used.iter().filter(|&&x| x & ATOM_TAG_INT == 0 && x >= first && x < size).max().copied();
        let mut user = vec![JsString::from_str(""); max.map_or(0, |m| (m - first + 1) as usize)];
        for &x in &used {
            if x & ATOM_TAG_INT == 0 && x >= first && x < size {
                user[(x - first) as usize] = r
                    .atom_entry(array, added.get(&x).copied().unwrap_or(x))
                    .unwrap_or_else(|| JsString::from_str(&format!("_atom_{x}")));
            }
        }
        let base_atoms = AtomTable { user, first_atom: first, flavor };
        // QuickJS 2026: bit 3 is `has_scope`, `var_kind` is in the high bits
        let shift = if r.l.q2026 || flavor.era() == Era::Q2020_09 {
            4
        } else {
            var_kind_shift(&addrs.iter().map(|a| &raw[a].func).collect::<Vec<_>>(), &base_atoms)
        };

        // roots, grouped by source file
        let mut files: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
        for &a in &addrs {
            if !referenced.contains(&a) {
                let fname = raw[&a].func.debug.as_ref().map_or(0, |d| d.filename);
                files.entry(fname).or_default().push(a);
            }
        }
        for (fname, roots) in files {
            let mut lost = 0;
            let mut built: Vec<(u64, Function)> =
                roots.iter().filter_map(|&a| Some((a, build(a, &mut raw, &mut lost, 0)?))).collect();
            if !known.is_empty() {
                built.retain(|(_, f)| !known.contains(&fingerprint(f, dialect, &base_atoms, &mut HashSet::new())));
            }
            if built.is_empty() {
                continue;
            }
            // each live top level is a program of its own; so are, together,
            // the functions that lost theirs
            let is_top = |f: &Function| is_top_level(f, &base_atoms.text(f.name));
            let (tops, rest): (Vec<_>, Vec<_>) = built.into_iter().partition(|(_, f)| is_top(f));
            let groups = tops.into_iter().map(|t| (true, vec![t])).chain((!rest.is_empty()).then_some((false, rest)));
            for (complete, mut built) in groups {
                let addr = built[0].0;
                let mut links = modules.remove(&addr).filter(|_| complete);
                // of the atoms of the runtime, those of this program
                let mut name = fname;
                let mut each = |change: &mut dyn FnMut(&mut u32)| {
                    built.iter_mut().for_each(|(_, f)| each_atom(f, dialect, change));
                    links.iter_mut().for_each(|l| l.each_atom(change));
                    change(&mut name);
                };
                let mut own = BTreeSet::new();
                each(&mut |x| own.extend((*x >= first && *x - first < base_atoms.user.len() as u32).then_some(*x)));
                let own: Vec<u32> = own.into_iter().collect();
                each(&mut |x| *x = own.binary_search(x).map_or(*x, |k| first + k as u32));
                let user = own.iter().map(|x| base_atoms.user[(x - first) as usize].clone()).collect();
                let mut atoms = AtomTable { user, first_atom: first, flavor };
                let mut root =
                    if complete { built.pop().unwrap().1 } else { synthetic_root(built, &mut atoms, dialect) };
                set_dialect(&mut root, dialect);
                fix_var_kinds(&mut root, shift);
                let mut n = 0;
                number(&mut root, &mut n);
                let value = if complete && is_module(&root) || links.as_ref().is_some_and(|l| l.names() > 0) {
                    let links = links.unwrap_or_default();
                    let has_tla = root.flags.func_kind != 0;
                    Value::Module(Box::new(Module {
                        name,
                        req_modules: links.req_modules,
                        attributes: Vec::new(),
                        exports: links.exports,
                        star_exports: links.star_exports,
                        imports: links.imports,
                        has_tla,
                        func: Box::new(root),
                    }))
                } else {
                    Value::Function(Box::new(root))
                };
                let unreadable = count_unreadable(&value);
                let names = if complete { Vec::new() } else { atoms.user[own.len()..].to_vec() };
                programs.push(Recovered {
                    names: names.iter().map(|n| n.to_string_lossy()).collect(),
                    file: if fname == 0 { String::new() } else { base_atoms.text(fname) },
                    addr,
                    complete,
                    program: Program {
                        atoms,
                        values: vec![value],
                        big_endian: false,
                        obj_refs: 0,
                        version: match flavor.era() {
                            Era::Q2023 => 1,
                            Era::Q2020_09 | Era::Q2024 => 2,
                            Era::Q2025_04 => 4,
                            _ => 5,
                        },
                        size: 0,
                        consistent: true,
                        july_or_september: false,
                        unclear_typeof: false,
                        written: Default::default(),
                    },
                    unreadable,
                    lost_values: std::mem::take(&mut lost),
                });
            }
        }
    }
    Scan { ptr: img.ptr, functions, runtimes: r.runtimes.values().filter(|x| x.is_some()).count(), programs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::opcodes::opcode_of;

    /// A memory image holding one runtime and one function
    /// `function mix(a, b) { return (a + b) * 1.5; }` from `mix.js`, laid
    /// out the way QuickJS does for pointer size `p`.
    fn image(p: u64, q2026: bool, msvc: bool, stripped: bool) -> (Vec<u8>, String) {
        let flavor = if q2026 { Flavor::Vanilla2026 } else { Flavor::Vanilla };
        image_with(p, q2026, msvc, stripped, flavor.table())
    }

    /// The same with the built-in atoms `table`.
    fn image_with(p: u64, q2026: bool, msvc: bool, stripped: bool, table: &[&str]) -> (Vec<u8>, String) {
        let base: u64 = if p == 8 { 0x7f00_1234_0000 } else { 0x1000_0000 };
        let mut mem = vec![0u8; 1 << 20];
        let mut top = 64usize;
        let mut alloc = |n: usize| {
            let a = top;
            top += n.div_ceil(16) * 16;
            a
        };
        let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
        let put_ptr = |m: &mut Vec<u8>, at: usize, v: u64| {
            if p == 8 {
                m[at..at + 8].copy_from_slice(&v.to_le_bytes())
            } else {
                m[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes())
            }
        };
        let l = Layout::new(p, q2026, msvc);
        // QuickJS 2026 objects follow an 8-byte allocator header holding the
        // GC type (byte 3) and the reference count (bytes 4..8)
        let hdr = if q2026 { 8 } else { 0 };
        let user = ["mix", "a", "b", "mix.js"];
        let n_atoms = table.len() + user.len();
        let array = alloc(n_atoms * p as usize);
        for i in 1..n_atoms {
            let text = if i < table.len() { table[i] } else { user[i - table.len()] };
            let s = alloc(hdr + 24 + text.len() + 1) + hdr;
            if q2026 {
                put(&mut mem, s - 4, &1u32.to_le_bytes());
            } else {
                put(&mut mem, s, &1u32.to_le_bytes());
            }
            put(&mut mem, s + l.str_len as usize, &(text.len() as u32).to_le_bytes());
            if !msvc && !q2026 {
                put(&mut mem, s + 8, &(1u32 << 30).to_le_bytes()); // hash
            }
            put(&mut mem, s + l.str_chars as usize, text.as_bytes());
            put_ptr(&mut mem, array + i * p as usize, base + s as u64);
        }
        let atom = |name: &str| (table.len() + user.iter().position(|u| *u == name).unwrap()) as u32;

        let rt = alloc(1200);
        put(&mut mem, rt + l.rt_atom_size as usize, &(n_atoms as u32).to_le_bytes());
        put_ptr(&mut mem, rt + l.rt_atom_array as usize, base + array as u64);
        let ctx = alloc(hdr + 64) + hdr;
        mem[if q2026 { ctx - 5 } else { ctx + 4 }] = GC_JS_CONTEXT;
        put_ptr(&mut mem, ctx + l.ctx_rt as usize, base + rt as u64);

        let d = if q2026 { Dialect::V2026 } else { Dialect::Vanilla };
        let bc = [
            opcode_of(d, "get_arg0"),
            opcode_of(d, "get_arg1"),
            opcode_of(d, "add"),
            opcode_of(d, "push_const8"),
            0,
            opcode_of(d, "mul"),
            opcode_of(d, "return"),
        ];
        let bc_at = alloc(bc.len());
        put(&mut mem, bc_at, &bc);
        let vd = alloc(32);
        put(&mut mem, vd, &atom("a").to_le_bytes());
        put(&mut mem, vd + l.vardef_size as usize, &atom("b").to_le_bytes());
        let cp = alloc(16);
        let bits = 1.5f64.to_bits();
        if p == 8 {
            put(&mut mem, cp, &bits.to_le_bytes());
            put(&mut mem, cp + 8, &(l.tag_float64 as u64).to_le_bytes());
        } else {
            let addend = (0x7ff8_0000 - i64::from(l.tag_first) + 1) as u64;
            put(&mut mem, cp, &bits.wrapping_sub(addend << 32).to_le_bytes());
        }

        let f = alloc(hdr + l.size as usize) + hdr;
        if q2026 {
            put(&mut mem, f - 4, &1u32.to_le_bytes());
            mem[f - 5] = GC_FUNCTION_BYTECODE;
        } else {
            put(&mut mem, f, &1u32.to_le_bytes());
            mem[f + 4] = GC_FUNCTION_BYTECODE;
        }
        let link = f + l.link() as usize;
        put_ptr(&mut mem, link, base + link as u64);
        put_ptr(&mut mem, link + p as usize, base + link as u64);
        mem[f + l.js_mode as usize + 1] = 0b11; // has_prototype, simple parameter list
        mem[f + l.js_mode as usize + 2] = 0b110; // arguments_allowed, has_debug
        put_ptr(&mut mem, f + l.bc_buf as usize, base + bc_at as u64);
        put(&mut mem, f + l.bc_len as usize, &(bc.len() as u32).to_le_bytes());
        put(&mut mem, f + l.func_name as usize, &atom("mix").to_le_bytes());
        put_ptr(&mut mem, f + l.vardefs as usize, if stripped { 0 } else { base + vd as u64 });
        put(&mut mem, f + l.arg_count as usize, &2u16.to_le_bytes());
        put(&mut mem, f + l.arg_count as usize + 4, &2u16.to_le_bytes());
        put(&mut mem, f + l.arg_count as usize + 6, &2u16.to_le_bytes());
        put_ptr(&mut mem, f + l.realm as usize, base + ctx as u64);
        put_ptr(&mut mem, f + l.cpool as usize, base + cp as u64);
        put(&mut mem, f + l.cpool_count as usize, &1u32.to_le_bytes());
        put(&mut mem, f + l.filename as usize, &atom("mix.js").to_le_bytes());

        let map = format!("0x0 0x{base:x} {} rw- [anon]\n", mem.len());
        (mem, map)
    }

    #[test]
    fn recovers_a_function_in_both_pointer_sizes() {
        for (p, q2026, msvc) in [
            (4, false, false),
            (8, false, false),
            (4, true, false),
            (8, true, false),
            (4, false, true),
            (8, false, true),
            (4, true, true),
            (8, true, true),
        ] {
            let (mem, map) = image(p, q2026, msvc, false);
            let img = Image::from_dump(mem, &map).unwrap();
            assert_eq!(img.ptr, p);
            let mut scan = recover(&img);
            assert_eq!(scan.functions, 1, "{p}-byte pointers, 2026: {q2026}, MSVC: {msvc}");
            assert_eq!(scan.programs.len(), 1);
            let r = &mut scan.programs[0];
            assert_eq!(r.file, "mix.js");
            assert!(!r.complete);
            let flavor = if q2026 { Flavor::Vanilla2026 } else { Flavor::Vanilla };
            assert_eq!(r.program.atoms.flavor, flavor, "{p}-byte pointers, 2026: {q2026}");
            let js = crate::decompiler::decompile_program(&mut r.program);
            assert!(js.contains("mix_") && js.contains("= function mix(a, b) {"), "{js}");
            assert!(js.contains("return (a + b) * 1.5;"), "{js}");
            // the same function read from a file is not reported again
            let known = fingerprints(&r.program);
            assert!(recover_unknown(&img, &known).programs.is_empty());
            assert_eq!(recover_all(&[img.clone(), img], &HashSet::new()).programs.len(), 1);
        }
    }

    /// A modified QuickJS: the atom table is elsewhere in `JSRuntime`, and the
    /// built-in atoms are in another order.
    #[test]
    fn moved_and_reordered_atoms() {
        for p in [4, 8] {
            let l = Layout::new(p, false, false);
            let (mut mem, map) = image(p, false, false, false);
            let base = Image::from_dump(mem.clone(), &map).unwrap().segs[0].addr;
            let word = |m: &[u8], at: usize| {
                let b = &m[at..at + p as usize];
                b.iter().rev().fold(0u64, |v, b| v << 8 | u64::from(*b))
            };
            let count = (Flavor::Vanilla.table().len() + 4) as u32;
            let (size_at, array_at) = (l.rt_atom_size as usize, l.rt_atom_array as usize);
            let rt = (0..mem.len() - 1200)
                .step_by(16)
                .find(|rt| {
                    mem[rt + size_at..rt + size_at + 4] == count.to_le_bytes() && word(&mem, rt + array_at) > base
                })
                .unwrap();
            let array = word(&mem, rt + array_at);
            mem[rt..rt + 256].fill(0);
            let moved = rt + 0x140;
            let size_at = moved - 2 * p as usize - 4;
            mem[size_at..size_at + 4].copy_from_slice(&count.to_le_bytes());
            mem[moved..moved + p as usize].copy_from_slice(&array.to_le_bytes()[..p as usize]);
            // atoms 1 to 9 the other way round
            let at = |i: usize| (array - base) as usize + i * p as usize;
            for i in 1..5 {
                for k in 0..p as usize {
                    mem.swap(at(i) + k, at(10 - i) + k);
                }
            }
            let img = Image::from_dump(mem, &map).unwrap();
            let runtime = Reader::new(&img, false, false).read_runtime(base + rt as u64).unwrap();
            assert_eq!(runtime.order.unwrap()[..11], [0, 9, 8, 7, 6, 5, 4, 3, 2, 1, 10]);
            let mut scan = recover(&img);
            assert_eq!((scan.functions, scan.programs[0].unreadable), (1, 0));
            let js = crate::decompiler::decompile_program(&mut scan.programs[0].program);
            assert!(js.contains("return (a + b) * 1.5;"), "{js}");
        }
        let atom = opcode_of(Dialect::Vanilla, "push_atom_value");
        let mut code = [atom, 2, 0, 0, 0, atom, 200, 0, 0, 0];
        let order = Some(vec![0, 7, 5]);
        renumber_atoms(&mut code, Dialect::Vanilla, &mut |x| *x = stock_atom(&order, *x));
        assert_eq!(code, [atom, 5, 0, 0, 0, atom, 200, 0, 0, 0]);
    }

    /// A modified QuickJS with built-in atoms of its own between the stock
    /// ones: these keep their numbers, the others follow the stock table.
    #[test]
    fn added_atoms() {
        let l = Layout::new(8, false, false);
        let (mut mem, map) = image(8, false, false, false);
        let base = Image::from_dump(mem.clone(), &map).unwrap().segs[0].addr;
        let table = Flavor::Vanilla.table();
        let count = table.len() + 4;
        let u64_at = |m: &[u8], at: usize| u64::from_le_bytes(m[at..at + 8].try_into().unwrap());
        let (size_at, array_at) = (l.rt_atom_size as usize, l.rt_atom_array as usize);
        let rt = (0..mem.len() - 1200)
            .step_by(16)
            .find(|rt| mem[rt + size_at..][..4] == (count as u32).to_le_bytes() && u64_at(&mem, rt + array_at) > base)
            .unwrap();
        let old = (u64_at(&mem, rt + array_at) - base) as usize;
        let mut entries: Vec<u64> = (0..count).map(|i| u64_at(&mem, old + i * 8)).collect();
        let (first, added) = (55, 21);
        for k in 0..added {
            let at = 0x90000 + k * 32;
            let text = format!("added{k:02}");
            mem[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
            mem[at + 4..at + 8].copy_from_slice(&(text.len() as u32).to_le_bytes());
            mem[at + 16..at + 16 + text.len()].copy_from_slice(text.as_bytes());
            entries.insert(first + k, base + at as u64);
        }
        for (i, e) in entries.iter().enumerate() {
            mem[0x80000 + i * 8..][..8].copy_from_slice(&e.to_le_bytes());
        }
        mem[rt + size_at..][..4].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        mem[rt + array_at..][..8].copy_from_slice(&(base + 0x80000).to_le_bytes());

        let img = Image::from_dump(mem, &map).unwrap();
        let reader = Reader::new(&img, false, false);
        let runtime = reader.read_runtime(base + rt as u64).unwrap();
        assert_eq!(runtime.flavor, Flavor::Vanilla);
        let mut numbers = HashSet::new();
        for i in 1..entries.len() as u32 {
            let text = reader.atom_entry(runtime.atom_array, i).unwrap().to_string_lossy();
            let n = stock_atom(&runtime.order, i);
            assert!(numbers.insert(n), "atom {i}: {n} is taken");
            match table.get(n as usize) {
                Some(s) => assert_eq!(text, *s),
                None => assert_eq!(runtime.in_memory(n), i, "{text}"),
            }
        }
        assert_eq!(stock_atom(&runtime.order, first as u32), table.len() as u32);
    }

    /// Built-in atoms added, missing and with other names, in any place: every
    /// name is still the right one.
    #[test]
    fn other_sets_of_atoms() {
        for flavor in [Flavor::Vanilla, Flavor::Frida, Flavor::OldFrida, Flavor::Frida2020_09, Flavor::Frida2026] {
            let q2026 = flavor.era() == Era::Q2026;
            let n = flavor.table().len();
            let own = ["own1", "own2", "own3"];
            // (where, how many are taken out, how many are put in)
            for (at, out, put) in [
                (0, 0, 0),
                (55, 0, 3),
                (55, 3, 0),
                (55, 2, 3),
                (n - 2, 0, 3),
                (n - 2, 1, 1),
                (n - 3, 3, 0),
                (n - 3, 3, 1),
            ] {
                let mut table = flavor.table().to_vec();
                table.splice(at..at + out, own[..put].iter().copied());
                for p in [4, 8] {
                    let what = format!("{flavor:?}, {p}-byte pointers: {out} atoms at {at} replaced by {put}");
                    let (mem, map) = image_with(p, q2026, false, false, &table);
                    let mut scan = recover(&Image::from_dump(mem, &map).unwrap());
                    assert_eq!(scan.functions, 1, "{what}");
                    let r = &mut scan.programs[0];
                    assert_eq!((r.program.atoms.flavor.era(), &r.file[..]), (flavor.era(), "mix.js"), "{what}");
                    let js = crate::decompiler::decompile_program(&mut r.program);
                    assert!(js.contains("= function mix(a, b) {"), "{what}: {js}");
                    // its four and the global it is assigned to
                    assert_eq!(r.program.atoms.user.len(), 5, "{what}");
                }
            }
        }
    }

    /// `JSBigInt` of QuickJS 2026: a length, then the limbs (of the size of a
    /// pointer).
    #[test]
    fn big_integers_of_2026() {
        for p in [4u64, 8] {
            let base = if p == 8 { 0x7f00_1234_0000u64 } else { 0x1000_0000 };
            let mut mem = vec![0xa5u8; 256];
            let n = -123456789012345678901234567890i128;
            mem[16..20].copy_from_slice(&(16 / p as u32).to_le_bytes());
            mem[16 + p as usize..][..16].copy_from_slice(&n.to_le_bytes());
            let img = Image::from_dump(mem, &format!("0 0x{base:x} 256 rw-")).unwrap();
            let r = Reader::new(&img, true, false);
            assert_eq!(r.big_int(TAG_BIG_INT_2026, base + 16), Some(n.to_string()), "{p}-byte pointers");
        }
    }

    /// Code compiled with "use strip" has no names for its locals.
    #[test]
    fn recovers_stripped_functions() {
        for (p, q2026) in [(4, false), (8, false), (4, true), (8, true)] {
            let (mem, map) = image(p, q2026, false, true);
            let mut scan = recover(&Image::from_dump(mem, &map).unwrap());
            assert_eq!(scan.functions, 1, "{p}-byte pointers, 2026: {q2026}");
            let prog = &mut scan.programs[0].program;
            let js = crate::decompiler::decompile_program(prog);
            let (_, args) = js.split_once("= function mix(").unwrap();
            let (a, b) = args.split_once(")").unwrap().0.split_once(", ").unwrap();
            assert!(js.contains(&format!("return ({a} + {b}) * 1.5;")), "{js}");
        }
    }

    /// Some programs keep the byte code encrypted, or renumber the
    /// instructions: it must not be shown as if it were the script's.
    #[test]
    fn unreadable_byte_code_is_reported() {
        for q2026 in [false, true] {
            let (mut mem, map) = image(8, q2026, false, false);
            let scan = recover(&Image::from_dump(mem.clone(), &map).unwrap());
            assert_eq!(scan.programs[0].unreadable, 0);
            let bc = scan.programs[0]
                .program
                .functions()
                .iter()
                .map(|f| f.bytecode.clone())
                .find(|b| mem.windows(b.len()).any(|w| w == &b[..]));
            let bc = bc.unwrap();
            let at = mem.windows(bc.len()).position(|w| w == &bc[..]).unwrap();
            for (k, b) in mem[at..at + bc.len()].iter_mut().enumerate() {
                *b ^= 0x5b_u8.wrapping_add(k as u8 * 37);
            }
            let mut scan = recover(&Image::from_dump(mem, &map).unwrap());
            assert_eq!(scan.functions, 1);
            let r = &mut scan.programs[0];
            assert_eq!(r.unreadable, 1);
            assert!(crate::disasm::disasm_text(&r.program).contains("not readable"));
            let js = crate::decompiler::decompile_program(&mut r.program);
            assert!(js.contains("= function mix(a, b) {") && js.contains("not readable"), "{js}");
        }
    }

    /// Every function of the byte code files in `dir`.
    fn functions_in(dir: &std::path::Path) -> Vec<(String, Function)> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().map_or(true, |x| x != "bin") {
                continue;
            }
            let Ok(prog) = crate::bytecode::value::parse_program(&std::fs::read(&p).unwrap(), None) else { continue };
            if prog.big_endian {
                continue; // (memory is only read on little-endian machines)
            }
            out.extend(prog.functions().into_iter().map(|f| (p.display().to_string(), f.clone())));
        }
        out
    }

    fn assert_all_readable(funcs: &[(String, Function)]) {
        let bad: Vec<String> = funcs
            .iter()
            .filter(|(_, f)| !is_code(f.dialect, f))
            .map(|(file, f)| format!("{file} #{} ({}, {} bytes)", f.index, f.dialect.name(), f.bytecode.len()))
            .collect();
        assert!(bad.is_empty(), "{} of {} taken for unreadable:\n{}", bad.len(), funcs.len(), bad.join("\n"));
    }

    /// Ordinary code must never be taken for encrypted code.
    #[test]
    fn ordinary_code_is_readable() {
        let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut funcs = functions_in(&tests.join("fixtures"));
        // QuickJS 2019 to 2026, Frida 14 to 17
        funcs.extend(functions_in(&tests.join("compat")));
        let kinds: HashSet<&str> = funcs.iter().map(|(_, f)| f.dialect.name()).collect();
        println!("{} functions {kinds:?}", funcs.len());
        assert!(funcs.len() > 300 && kinds.len() > 8, "{} {kinds:?}", funcs.len());
        assert_all_readable(&funcs);
    }

    /// `f() { delete super.x; }` ends with an error thrown: `throw_var` in the
    /// releases of 2020.
    #[test]
    fn code_can_end_with_an_error() {
        let funcs = functions_in(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat"));
        let mut seen = HashSet::new();
        for (_, f) in funcs {
            let named = |n: &str| (0..=255u8).find(|b| f.dialect.info(*b).name == n);
            let throw = named("throw_error").or_else(|| named("throw_var")).unwrap();
            let bytecode = vec![throw, 0, 0, 0, 0, 3];
            seen.insert(f.dialect.info(throw).name);
            assert!(is_code(f.dialect, &Function { bytecode, ..f.clone() }), "{}", f.dialect.name());
        }
        assert_eq!(seen.len(), 2);
    }

    /// The same on the byte code files of the directories in
    /// `JARONA_READABLE` (separated by `:`): other releases, real scripts.
    #[test]
    #[ignore = "needs JARONA_READABLE"]
    fn code_of_other_files_is_readable() {
        for dir in std::env::var("JARONA_READABLE").unwrap().split(':') {
            let funcs = functions_in(std::path::Path::new(dir));
            assert!(!funcs.is_empty(), "nothing in {dir}");
            let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
            funcs.iter().for_each(|(_, f)| *kinds.entry(f.dialect.name()).or_default() += 1);
            println!("{dir}: {} functions {kinds:?}", funcs.len());
            assert_all_readable(&funcs);
        }
    }

    /// The opposite mistake: encrypted or renumbered code taken for code.
    #[test]
    fn protected_code_is_unreadable() {
        let funcs = functions_in(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"));
        let mut s = 7u64;
        let mut next = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 56) as u8
        };
        // a numbering of its own for the instructions
        let mut perm: Vec<u8> = (0..=255).collect();
        for i in (1..256).rev() {
            perm.swap(i, next() as usize % (i + 1));
        }
        let (mut total, mut encrypted, mut renumbered) = (0, 0, 0);
        for (_, f) in funcs.iter().filter(|(_, f)| f.bytecode.len() >= 16) {
            total += 1;
            let mut g = f.clone();
            g.bytecode.iter_mut().for_each(|b| *b ^= next());
            encrypted += usize::from(is_code(g.dialect, &g));
            g.bytecode = f.bytecode.clone();
            let mut pc = 0;
            while pc < g.bytecode.len() {
                let size = f.dialect.info(f.bytecode[pc]).size as usize;
                g.bytecode[pc] = perm[f.bytecode[pc] as usize];
                pc += size.max(1);
            }
            renumbered += usize::from(is_code(g.dialect, &g));
        }
        println!("{total} functions, passed: {encrypted} encrypted, {renumbered} renumbered");
        assert!(total > 200 && encrypted * 100 <= total && renumbered * 100 <= total);
    }

    /// Memory next to each other can be listed as several ranges.
    #[test]
    fn objects_across_ranges() {
        let (mem, map) = image(8, false, false, false);
        let base = Image::from_dump(mem.clone(), &map).unwrap().segs[0].addr;
        let map: String = (0..mem.len()).step_by(64).map(|k| format!("{k} {} 64 rw-\n", base + k as u64)).collect();
        assert_eq!(recover(&Image::from_dump(mem.clone(), &map).unwrap()).functions, 1);
    }

    /// Values that share what they point to cannot fill the memory.
    #[test]
    fn work_is_limited() {
        let (mut mem, map) = image(8, false, false, false);
        let (base, l) = (0x7f00_1234_0000u64, Layout::new(8, false, false));
        let f = {
            let img = Image::from_dump(mem.clone(), &map).unwrap();
            let raw = Reader::new(&img, false, false).functions();
            let at = *raw.keys().next().unwrap();
            (at - base) as usize
        };
        // a string of 1 MiB, 20000 constants that are all it
        let (text, constants) = (mem.len(), mem.len() + (1 << 20) + 32);
        mem.resize(constants + 20000 * 16, b'x');
        mem[text + 4..text + 8].copy_from_slice(&(1u32 << 20).to_le_bytes());
        for k in 0..20000 {
            let at = constants + k * 16;
            mem[at..at + 8].copy_from_slice(&(base + text as u64).to_le_bytes());
            mem[at + 8..at + 16].copy_from_slice(&i64::from(TAG_STRING).to_le_bytes());
        }
        mem[f + l.cpool as usize..][..8].copy_from_slice(&(base + constants as u64).to_le_bytes());
        mem[f + l.cpool_count as usize..][..4].copy_from_slice(&20000u32.to_le_bytes());
        let img = Image::from_dump(mem.clone(), &format!("0 0x{base:x} {} rw-", mem.len())).unwrap();
        let scan = recover(&img);
        let program = &scan.programs[0].program;
        let strings =
            program.functions().iter().flat_map(|f| &f.cpool).filter(|v| matches!(v, Value::String(_))).count();
        assert!((1..500).contains(&strings) && scan.programs[0].lost_values == 20000 - strings, "{strings}");
    }

    #[test]
    fn large_images_have_a_limit_too() {
        assert_eq!(most_copied(1 << 20), (8 << 20) + (1 << 26));
        assert_eq!(most_copied(1 << 31), 1 << 29);
    }

    /// Images with wrong pointers, counts and flags, or cut short.
    #[test]
    fn damaged_images_are_harmless() {
        let mut s = 7u64;
        let mut next = |n: usize| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 33) as usize % n
        };
        for (p, q2026, msvc) in
            [(4, false, false), (8, false, false), (4, true, false), (8, true, false), (8, true, true)]
        {
            let (mem, map) = image(p, q2026, msvc, false);
            let base = Image::from_dump(mem.clone(), &map).unwrap().segs[0].addr;
            let used = mem.iter().rposition(|b| *b != 0).unwrap() + 1;
            // the runtime, the context, the function and what it points to
            // come after the atoms
            let from = used - 1600;
            for round in 0..15 {
                let mut mem = mem[..used + 64].to_vec();
                for _ in 0..1 + round % 4 {
                    let at = from + next(1600 / 4) * 4;
                    let value = match next(5) {
                        0 => base + next(used) as u64,
                        1 => base + mem.len() as u64 - next(16) as u64,
                        2 => u64::MAX,
                        3 => next(1 << 20) as u64,
                        _ => 1 << next(63),
                    };
                    mem[at..at + p as usize].copy_from_slice(&value.to_le_bytes()[..p as usize]);
                }
                if round % 5 == 0 {
                    mem.truncate(used - next(1600));
                }
                let img = Image::from_dump(mem.clone(), &format!("0 0x{base:x} {} rw-", mem.len())).unwrap();
                top_levels(&img);
                for r in &mut recover(&img).programs {
                    crate::disasm::disasm_text(&r.program);
                    crate::decompiler::decompile_program(&mut r.program);
                }
            }
        }
    }

    #[test]
    fn noise_and_bad_maps_are_harmless() {
        let mut s = 7u64;
        let data: Vec<u8> = (0..1 << 18)
            .map(|_| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                (s >> 56) as u8
            })
            .collect();
        for map in ["0x0 0x10000 262144 rw-", "0 0x7f0000000000 262144 rw- x", "0x0 0x10 1 rw-\n0x1 0x8 2 r--"] {
            let img = Image::from_dump(data.clone(), map).unwrap();
            assert!(recover(&img).programs.is_empty());
        }
        for bad in ["", "0x0 0x10", "0x0 0x10 999999999 rw-", "0x0 0xffffffffffffff00 16 rw-", "zz 0x10 4 rw-"] {
            assert!(Image::from_dump(data.clone(), bad).is_err(), "{bad}");
        }
    }
}
