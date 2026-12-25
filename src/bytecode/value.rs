//! Parser for the QuickJS object serialisation format (`JS_WriteObject`).

use std::collections::HashMap;

use super::jsstring::JsString;
use super::opcodes::{
    detect_dialect, Dialect, Era, Fmt, ATOMS_2025_04, ATOMS_2025_09, ATOMS_2026, ATOMS_FRIDA, ATOMS_FRIDA_2020_09,
    ATOMS_FRIDA_2026, ATOMS_OLD_FRIDA, ATOMS_OLD_VANILLA, ATOMS_VANILLA,
};
use super::reader::{rd_u32, wr_u32, PResult, ParseError, Reader};

pub const MAX_ATOMS: usize = 1 << 20;
pub const MAX_CPOOL: usize = 1 << 20;
pub const MAX_BYTECODE_LEN: usize = 64 * 1024 * 1024;
pub const MAX_STRING_LEN: usize = 16 * 1024 * 1024;
pub const MAX_OBJ_REFS: usize = 1 << 20;
pub const MAX_ITEMS: usize = 1 << 24;
/// Values that take more room than their bytes in the file (big numbers with
/// a large exponent, shared memory): the most that one parse may add.
const MAX_GROWTH: u64 = 64 * 1024 * 1024;
/// Maximum nesting of serialised values (protects the parser's stack).
pub const MAX_DEPTH: usize = 400;

/// Atoms with this bit set are integers (`JS_ATOM_TAG_INT`).
pub const ATOM_TAG_INT: u32 = 1 << 31;

/// Which built-in atom table the producing runtime used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// Stock QuickJS 2024-01-13 and later.
    Vanilla,
    /// Frida's fork (one extra atom), 2024 atom set.
    Frida,
    /// Stock QuickJS up to 2023-12-09.
    OldVanilla,
    /// Frida's fork, atom set of 2023-12-09 and earlier.
    OldFrida,
    /// Stock QuickJS 2025-04-26.
    Vanilla2025_04,
    /// Stock QuickJS 2025-09-13.
    Vanilla2025_09,
    /// Stock QuickJS 2026-06-04.
    Vanilla2026,
    /// Frida's 2026 fork (Frida 17.24 and later).
    Frida2026,
    Vanilla2019,
    Vanilla2020_01,
    Vanilla2020_04,
    Vanilla2020_07,
    Vanilla2020_09,
    /// Frida's 2020-09 fork (Frida 14.0).
    Frida2020_09,
}

impl Flavor {
    pub fn name(self) -> &'static str {
        match self {
            Flavor::Vanilla => "vanilla",
            Flavor::Frida => "frida",
            Flavor::OldVanilla => "vanilla-2023",
            Flavor::OldFrida => "frida-2023",
            Flavor::Vanilla2025_04 => "vanilla-2025-04",
            Flavor::Vanilla2025_09 => "vanilla-2025-09",
            Flavor::Vanilla2026 => "vanilla-2026",
            Flavor::Frida2026 => "frida-2026",
            Flavor::Vanilla2019 => Dialect::V2019.name(),
            Flavor::Vanilla2020_01 => Dialect::V2020_01.name(),
            Flavor::Vanilla2020_04 => Dialect::V2020_04.name(),
            Flavor::Vanilla2020_07 => "vanilla-2020-07",
            Flavor::Vanilla2020_09 => Dialect::V2020_09.name(),
            Flavor::Frida2020_09 => Dialect::Frida2020_09.name(),
        }
    }

    pub const ALL: [Flavor; 14] = [
        Flavor::Vanilla,
        Flavor::Frida,
        Flavor::OldVanilla,
        Flavor::OldFrida,
        Flavor::Vanilla2025_04,
        Flavor::Vanilla2025_09,
        Flavor::Vanilla2026,
        Flavor::Frida2026,
        Flavor::Vanilla2019,
        Flavor::Vanilla2020_04,
        Flavor::Vanilla2020_09,
        Flavor::Vanilla2020_01,
        Flavor::Vanilla2020_07,
        Flavor::Frida2020_09,
    ];

    pub fn era(self) -> Era {
        match self {
            Flavor::OldVanilla | Flavor::OldFrida => Era::Q2023,
            Flavor::Vanilla2019 => Era::Q2019,
            Flavor::Vanilla2020_01 | Flavor::Vanilla2020_04 => Era::Q2020_04,
            Flavor::Vanilla2020_07 | Flavor::Vanilla2020_09 | Flavor::Frida2020_09 => Era::Q2020_09,
            Flavor::Vanilla | Flavor::Frida => Era::Q2024,
            Flavor::Vanilla2025_04 => Era::Q2025_04,
            Flavor::Vanilla2025_09 => Era::Q2025_09,
            Flavor::Vanilla2026 | Flavor::Frida2026 => Era::Q2026,
        }
    }

    /// Frida's atom set (one extra built-in atom).
    pub fn is_frida(self) -> bool {
        matches!(self, Flavor::Frida | Flavor::OldFrida | Flavor::Frida2020_09 | Flavor::Frida2026)
    }

    /// Atom flavour and opcode numberings of the same QuickJS release.
    pub(crate) fn candidates(self) -> &'static [Dialect] {
        match self {
            Flavor::Vanilla | Flavor::Frida => &[Dialect::Vanilla, Dialect::Frida],
            Flavor::OldVanilla | Flavor::OldFrida => &[Dialect::OldVanilla, Dialect::OldFrida],
            Flavor::Vanilla2019 => &[Dialect::V2019],
            // January still had get_super_ctor. July gained the errors
            // atom before September changed the typeof opcodes.
            Flavor::Vanilla2020_01 => &[Dialect::V2020_01],
            Flavor::Vanilla2020_04 | Flavor::Vanilla2020_07 => &[Dialect::V2020_04],
            Flavor::Vanilla2020_09 => &[Dialect::V2020_09],
            Flavor::Frida2020_09 => &[Dialect::V2020_09, Dialect::Frida2020_09],
            Flavor::Vanilla2025_04 => &[Dialect::V2025_04],
            Flavor::Vanilla2025_09 => &[Dialect::V2025_09],
            Flavor::Vanilla2026 | Flavor::Frida2026 => &[Dialect::V2026, Dialect::Frida2026],
        }
    }

    pub(crate) fn table(self) -> &'static [&'static str] {
        match self {
            Flavor::Vanilla => &ATOMS_VANILLA,
            Flavor::Frida => &ATOMS_FRIDA,
            Flavor::OldVanilla => &ATOMS_OLD_VANILLA,
            Flavor::OldFrida => &ATOMS_OLD_FRIDA,
            Flavor::Vanilla2019 => &super::tables::ATOMS_2019,
            Flavor::Vanilla2020_01 | Flavor::Vanilla2020_04 => &super::tables::ATOMS_2020_04,
            Flavor::Vanilla2020_07 | Flavor::Vanilla2020_09 => &super::tables::ATOMS_2020_09,
            Flavor::Frida2020_09 => &ATOMS_FRIDA_2020_09,
            Flavor::Vanilla2025_04 => &ATOMS_2025_04,
            Flavor::Vanilla2025_09 => &ATOMS_2025_09,
            Flavor::Vanilla2026 => &ATOMS_2026,
            Flavor::Frida2026 => &ATOMS_FRIDA_2026,
        }
    }

    /// `JS_ATOM_END` of the runtime: the first user atom index.
    pub fn first_atom(self) -> u32 {
        self.table().len() as u32
    }

    fn builtin(self, idx: u32) -> Option<&'static str> {
        let t = self.table();
        if idx == 0 {
            return None;
        }
        t.get(idx as usize).copied()
    }
}

/// The atoms of a file: the built-in table of the producing runtime plus
/// the user atoms of every blob (kept side by side in one arena).
#[derive(Clone, Debug)]
pub struct AtomTable {
    pub user: Vec<JsString>,
    pub first_atom: u32,
    pub flavor: Flavor,
}

/// What an atom refers to.
pub enum AtomRef<'a> {
    Int(u32),
    Builtin(&'static str),
    User(&'a JsString),
    /// The atom index does not resolve (corrupt or misdetected input).
    Invalid(String),
}

impl AtomTable {
    pub fn resolve(&self, atom: u32) -> AtomRef<'_> {
        if atom & ATOM_TAG_INT != 0 {
            return AtomRef::Int(atom & !ATOM_TAG_INT);
        }
        if atom < self.first_atom {
            return match self.flavor.builtin(atom) {
                Some(s) => AtomRef::Builtin(s),
                None => AtomRef::Invalid(format!("_builtin_{atom}")),
            };
        }
        match self.user.get((atom - self.first_atom) as usize) {
            Some(s) => AtomRef::User(s),
            None => AtomRef::Invalid(format!("_atom_oob_{atom}")),
        }
    }

    /// The atom as display text.
    pub fn text(&self, atom: u32) -> String {
        match self.resolve(atom) {
            AtomRef::Int(n) => n.to_string(),
            AtomRef::Builtin(s) => s.to_string(),
            AtomRef::User(s) => s.to_string_lossy(),
            AtomRef::Invalid(s) => s,
        }
    }

    /// The atom as a JavaScript string.
    pub fn js(&self, atom: u32) -> JsString {
        match self.resolve(atom) {
            AtomRef::User(s) => s.clone(),
            other => JsString::from_str(&match other {
                AtomRef::Int(n) => n.to_string(),
                AtomRef::Builtin(s) => s.to_string(),
                AtomRef::Invalid(s) => s,
                AtomRef::User(_) => unreachable!(),
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FuncFlags {
    pub has_prototype: bool,
    pub has_simple_parameter_list: bool,
    pub is_derived_class_constructor: bool,
    pub need_home_object: bool,
    /// 0 normal, 1 generator, 2 async, 3 async generator.
    pub func_kind: u8,
    pub new_target_allowed: bool,
    pub super_call_allowed: bool,
    pub super_allowed: bool,
    pub arguments_allowed: bool,
    pub has_debug: bool,
}

#[derive(Clone, Debug)]
pub struct VarDef {
    pub name: u32,
    /// Block scope depth (QuickJS 2026 keeps only whether it is not 0).
    pub scope_level: i32,
    pub scope_next: i32,
    pub var_kind: u8,
    pub is_const: bool,
    pub is_lexical: bool,
    pub is_captured: bool,
}

#[derive(Clone, Debug)]
pub struct ClosureVar {
    pub name: u32,
    pub var_idx: i32,
    /// What the variable refers to: one of the `CLOSURE_*` values.
    pub closure_type: u8,
    pub is_local: bool,
    pub is_arg: bool,
    pub is_const: bool,
    pub is_lexical: bool,
    pub var_kind: u8,
}

/// `ClosureVar::closure_type`: a local variable of the parent function.
pub const CLOSURE_LOCAL: u8 = 0;
/// An argument of the parent function.
pub const CLOSURE_ARG: u8 = 1;
/// A closure variable of the parent function.
pub const CLOSURE_REF: u8 = 2;
/// QuickJS 2026: a global variable reached through the parent's closure.
pub const CLOSURE_GLOBAL_REF: u8 = 3;
/// QuickJS 2026: a global declaration of a script (`var`, functions).
pub const CLOSURE_GLOBAL_DECL: u8 = 4;
/// QuickJS 2026: a global variable used by a script.
pub const CLOSURE_GLOBAL: u8 = 5;
/// QuickJS 2026: a module variable definition.
pub const CLOSURE_MODULE_DECL: u8 = 6;
/// QuickJS 2026: a module import.
pub const CLOSURE_MODULE_IMPORT: u8 = 7;

impl ClosureVar {
    /// A global variable (QuickJS 2026 reaches globals through closure
    /// variables).
    pub fn is_global(&self) -> bool {
        matches!(self.closure_type, CLOSURE_GLOBAL_REF | CLOSURE_GLOBAL_DECL | CLOSURE_GLOBAL)
    }
}

#[derive(Clone, Debug)]
pub struct DebugInfo {
    pub filename: u32,
    /// First line (0 when the format does not record it).
    pub line_num: i32,
    pub pc2line: Vec<u8>,
    /// Source text kept by QuickJS 2025 and later (`debug.source`).
    pub source: Option<Vec<u8>>,
}

/// A compiled function (`JSFunctionBytecode`).
#[derive(Clone, Debug)]
pub struct Function {
    pub flags: FuncFlags,
    pub js_mode: u8,
    pub name: u32,
    pub arg_count: u16,
    pub var_count: u16,
    pub defined_arg_count: u16,
    pub stack_size: u16,
    /// Arguments first, then the local variables.
    pub vardefs: Vec<VarDef>,
    pub closure_vars: Vec<ClosureVar>,
    pub bytecode: Vec<u8>,
    pub debug: Option<DebugInfo>,
    pub cpool: Vec<Value>,
    /// 1-based index in parse completion order (children first).
    pub index: usize,
    pub dialect: Dialect,
    /// The byte code read from memory is not code in any numbering known
    /// (encrypted, or made for a modified QuickJS).
    pub unreadable: bool,
    /// What the decompiler reads in place of `bytecode`, once obfuscation
    /// is undone.
    pub clean: Option<super::insn::Code>,
}

impl Function {
    pub fn is_generator(&self) -> bool {
        self.flags.func_kind & 1 != 0
    }
    pub fn is_async(&self) -> bool {
        self.flags.func_kind & 2 != 0
    }
}

#[derive(Clone, Debug)]
pub struct ExportEntry {
    /// 0 = local, 1 = indirect (re-export).
    pub export_type: u8,
    /// Local: closure variable index; indirect: required module index.
    pub var_idx: i32,
    pub local_name: u32,
    pub export_name: u32,
}

#[derive(Clone, Debug)]
pub struct ImportEntry {
    pub var_idx: i32,
    pub import_name: u32,
    pub req_module_idx: i32,
}

#[derive(Clone, Debug)]
pub struct Module {
    pub name: u32,
    pub req_modules: Vec<u32>,
    /// `with { type: "json" }` of each of them (2025-09 and later).
    pub attributes: Vec<Vec<(u32, Value)>>,
    pub exports: Vec<ExportEntry>,
    pub star_exports: Vec<i32>,
    pub imports: Vec<ImportEntry>,
    pub has_tla: bool,
    pub func: Box<Function>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BigKind {
    Int,
    Float,
    Decimal,
}

/// A serialised value (constant pool entry or top-level object).
#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Undefined,
    Bool(bool),
    Int32(i32),
    Float64(f64),
    String(JsString),
    Object(Vec<(u32, Value)>),
    Array(Vec<Value>),
    /// Tagged template object: cooked strings and the `raw` array.
    Template {
        items: Vec<Value>,
        raw: Box<Value>,
    },
    /// Big number: decimal digits (with an exponent for floats), sign
    /// included.
    BigNum {
        kind: BigKind,
        digits: String,
    },
    Function(Box<Function>),
    Module(Box<Module>),
    TypedArray {
        array_tag: u8,
        len: u32,
        offset: u32,
        buffer: Box<Value>,
    },
    ArrayBuffer(Vec<u8>),
    SharedArrayBuffer(Vec<u8>),
    Date(Box<Value>),
    ObjectValue(Box<Value>),
    ObjectReference(u32),
}

/// Result of parsing a whole file.
#[derive(Clone, Debug)]
pub struct Program {
    pub atoms: AtomTable,
    pub values: Vec<Value>,
    pub big_endian: bool,
    pub obj_refs: usize,
    pub version: u8,
    /// Bytes of the input taken by the blobs that were read.
    pub size: usize,
    /// False when no supported release reads the input cleanly: names and
    /// opcodes are then a best guess and may be wrong.
    pub consistent: bool,
    /// The input fits the releases of July and September 2020 equally well.
    pub july_or_september: bool,
    /// ... but means something else in each: see `EarlySigns`.
    pub unclear_typeof: bool,
    /// Names some function of the program assigns (see the decompiler's
    /// `written_names`), computed on first use.
    pub written: std::sync::OnceLock<std::collections::HashSet<String>>,
}

impl Program {
    /// Every function of the program in parse order (children first).
    pub fn functions(&self) -> Vec<&Function> {
        fn walk<'a>(f: &'a Function, out: &mut Vec<&'a Function>) {
            for v in &f.cpool {
                if let Value::Function(c) = v {
                    walk(c, out);
                }
            }
            out.push(f);
        }
        let mut out = Vec::new();
        for v in &self.values {
            match v {
                Value::Function(f) => walk(f, &mut out),
                Value::Module(m) => walk(&m.func, &mut out),
                _ => {}
            }
        }
        out
    }
}

const TAG_NULL: u8 = 1;
const TAG_UNDEFINED: u8 = 2;
const TAG_BOOL_FALSE: u8 = 3;
const TAG_BOOL_TRUE: u8 = 4;
const TAG_INT32: u8 = 5;
const TAG_FLOAT64: u8 = 6;
const TAG_STRING: u8 = 7;
const TAG_OBJECT: u8 = 8;
const TAG_ARRAY: u8 = 9;
const TAG_BIG_INT: u8 = 10;
const TAG_BIG_FLOAT: u8 = 11;
const TAG_BIG_DECIMAL: u8 = 12;
const TAG_TEMPLATE_OBJECT: u8 = 13;
const TAG_FUNCTION_BYTECODE: u8 = 14;
const TAG_MODULE: u8 = 15;
const TAG_TYPED_ARRAY: u8 = 16;
const TAG_ARRAY_BUFFER: u8 = 17;
const TAG_SHARED_ARRAY_BUFFER: u8 = 18;
const TAG_DATE: u8 = 19;
const TAG_OBJECT_VALUE: u8 = 20;
const TAG_OBJECT_REFERENCE: u8 = 21;

/// Is `b` a plausible blob header (byte code version byte)?
pub fn is_version_byte(b: u8) -> bool {
    matches!(b & 0x3f, 1 | 2) || b == 4 || b == 5
}

/// Tag numbering of byte code version 4 and later (`bigfloat` and
/// `bigdecimal` gone): map onto the older numbering used here.
fn tag_2025(tag: u8) -> u8 {
    match tag {
        11..=19 => tag + 2,
        20.. => 0,
        t => t,
    }
}

fn takes_atom(fmt: Fmt) -> bool {
    matches!(fmt, Fmt::atom | Fmt::atom_u8 | Fmt::atom_u16 | Fmt::atom_label_u8 | Fmt::atom_label_u16)
}

impl Era {
    /// A value tag in the numbering used here.
    fn tag(self, tag: u8) -> Option<u8> {
        match self {
            // BigDecimal was inserted before template objects in 2020.
            Era::Q2019 => match tag {
                12..=14 => Some(tag + 1),
                15.. => None,
                _ => Some(tag),
            },
            era if era.is_2025() => Some(tag_2025(tag)),
            _ => Some(tag),
        }
    }
}

struct Parser<'a> {
    r: Reader<'a>,
    era: Era,
    atoms: AtomTable,
    blob_atom_count: u32,
    blob_atom_base: u32,
    /// The first index of the blob's own atoms.
    blob_first: u32,
    max_user_ref: Option<u32>,
    /// A byte code atom operand points past the blob's atom table.
    bc_atom_oob: bool,
    /// Every atom reference must be in the atom table.
    strict: bool,
    obj_refs: usize,
    func_count: usize,
    depth: usize,
    /// Counted against `MAX_GROWTH`.
    growth: u64,
    /// Opcode numbering forced for every function (None: detect).
    dialect: Option<Dialect>,
}

impl<'a> Parser<'a> {
    fn err<T>(&self, msg: impl Into<String>) -> PResult<T> {
        self.r.err(msg)
    }

    /// Read one blob header: version byte and atom table.
    fn atom_table(&mut self) -> PResult<u8> {
        let version = self.r.u8()?;
        if !is_version_byte(version) {
            return self.err("unsupported byte code version");
        }
        if !self.era.accepts_version(version) {
            return self.err("byte code version of another QuickJS release");
        }
        self.r.big_endian = !self.era.is_2025() && version & 0x40 != 0;
        let count = self.r.leb128_usize("atom count", MAX_ATOMS)?;
        if self.atoms.user.len() + count > MAX_ATOMS {
            return self.err("too many atoms");
        }
        self.blob_atom_base = self.atoms.user.len() as u32;
        self.blob_atom_count = count as u32;
        self.max_user_ref = None;
        self.bc_atom_oob = false;
        for _ in 0..count {
            let s = self.string()?;
            self.atoms.user.push(s);
        }
        // Plain values (JSON modules) are written without the names of the
        // runtime.
        let code = self
            .r
            .peek_u8()
            .and_then(|t| self.era.tag(t))
            .is_some_and(|t| matches!(t, TAG_FUNCTION_BYTECODE | TAG_MODULE));
        self.blob_first = if code { self.atoms.first_atom } else { 1 };
        Ok(version & 0x3f)
    }

    fn string(&mut self) -> PResult<JsString> {
        let v = self.r.leb128()?;
        let wide = v & 1 != 0;
        let len = (v >> 1) as usize;
        if len > MAX_STRING_LEN {
            return self.err("string too long");
        }
        if wide {
            let raw = self.r.bytes(len * 2)?;
            let be = self.r.big_endian;
            let units = raw
                .chunks_exact(2)
                .map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
                .collect();
            Ok(JsString::from_utf16(units))
        } else {
            Ok(JsString::from_latin1(self.r.bytes(len)?))
        }
    }

    /// Read an atom reference and translate it into the arena numbering.
    fn atom(&mut self) -> PResult<u32> {
        let v = self.r.leb128()?;
        if v & 1 != 0 {
            return Ok((v >> 1) | ATOM_TAG_INT);
        }
        let idx = v >> 1;
        if idx < self.blob_first {
            return Ok(idx);
        }
        let rel = idx - self.blob_first;
        if rel >= self.blob_atom_count {
            return self.err("atom index out of range");
        }
        self.max_user_ref = Some(self.max_user_ref.map_or(rel, |m| m.max(rel)));
        Ok(self.atoms.first_atom + self.blob_atom_base + rel)
    }

    fn leb_u16(&mut self) -> PResult<u16> {
        Ok(self.r.leb128()? as u16)
    }

    fn leb_i32(&mut self) -> PResult<i32> {
        Ok(self.r.leb128()? as i32)
    }

    fn add_obj_ref(&mut self) -> PResult<()> {
        if self.obj_refs >= MAX_OBJ_REFS {
            return self.err("too many object references");
        }
        self.obj_refs += 1;
        Ok(())
    }

    fn grow(&mut self, bytes: u64) -> PResult<()> {
        self.growth = self.growth.saturating_add(bytes);
        if self.growth > MAX_GROWTH {
            return self.err("values too large");
        }
        Ok(())
    }

    /// Byte code atom operands hold blob-local indices: shift them into the
    /// arena (only needed from the second blob on).  They also count for
    /// the atom-table consistency check: some user atoms are referenced only
    /// from instructions.
    fn patch_bytecode_atoms(&mut self, bc: &mut [u8], dialect: Dialect) {
        let base = self.blob_atom_base;
        let first = self.atoms.first_atom;
        let be = self.r.big_endian;
        let mut pc = 0;
        while pc < bc.len() {
            let info = dialect.info(bc[pc]);
            if info.size == 0 || pc + info.size as usize > bc.len() {
                break;
            }
            if takes_atom(info.fmt) {
                let v = rd_u32(&bc[pc + 1..], be);
                if v & ATOM_TAG_INT == 0 && v >= first {
                    let rel = v - first;
                    if rel >= self.blob_atom_count {
                        self.bc_atom_oob = true;
                    } else {
                        self.max_user_ref = Some(self.max_user_ref.map_or(rel, |m| m.max(rel)));
                    }
                    if base != 0 {
                        wr_u32(&mut bc[pc + 1..], v + base, be);
                    }
                }
            }
            pc += info.size as usize;
        }
    }

    fn function(&mut self) -> PResult<Function> {
        let v16 = self.r.u16()?;
        let bit = |n: u32| (v16 >> n) & 1 != 0;
        let flags = FuncFlags {
            has_prototype: bit(0),
            has_simple_parameter_list: bit(1),
            is_derived_class_constructor: bit(2),
            need_home_object: bit(3),
            func_kind: ((v16 >> 4) & 3) as u8,
            new_target_allowed: bit(6),
            super_call_allowed: bit(7),
            super_allowed: bit(8),
            arguments_allowed: bit(9),
            has_debug: bit(10),
            // gone in QuickJS 2025: the bits after it move down
        };
        let v2026 = self.era == Era::Q2026;
        let js_mode = self.r.u8()?;
        let name = self.atom()?;
        let arg_count = self.leb_u16()?;
        let var_count = self.leb_u16()?;
        let defined_arg_count = self.leb_u16()?;
        let stack_size = self.leb_u16()?;
        if v2026 {
            // the number of captured variables on the stack frame
            self.leb_u16()?;
        }
        let closure_var_count = self.r.leb128_usize("closure variable count", MAX_ITEMS)?;
        let cpool_count = self.r.leb128_usize("constant pool size", MAX_CPOOL)?;
        let byte_code_len = self.r.leb128_usize("byte code length", MAX_BYTECODE_LEN)?;
        let local_count = self.r.leb128_usize("local count", MAX_ITEMS)?;

        let mut vardefs = Vec::with_capacity(local_count.min(4096));
        for _ in 0..local_count {
            let name = self.atom()?;
            let mut scope_level = if v2026 { 0 } else { self.leb_i32()? };
            let scope_next = self.leb_i32()?.wrapping_sub(1);
            if v2026 {
                self.leb_u16()?; // var_ref_idx
            }
            let v8 = self.r.u8()?;
            if v2026 && v8 & 0x80 != 0 {
                scope_level = 1; // has_scope
            }
            // Before November 2020 bit 4 was is_func_var. The flags
            // following it therefore occupy bits 5..7 instead of 4..6.
            let attrs = if self.era < Era::Q2023 { v8 >> 1 } else { v8 };
            vardefs.push(VarDef {
                name,
                scope_level,
                scope_next,
                var_kind: v8 & 0xf,
                is_const: attrs & 0x10 != 0,
                is_lexical: attrs & 0x20 != 0,
                is_captured: attrs & 0x40 != 0,
            });
        }
        let mut closure_vars = Vec::with_capacity(closure_var_count.min(4096));
        for _ in 0..closure_var_count {
            let name = self.atom()?;
            let var_idx = self.leb_i32()?;
            closure_vars.push(if v2026 {
                let v = self.r.u16()?;
                let closure_type = (v & 7) as u8;
                ClosureVar {
                    name,
                    var_idx,
                    closure_type,
                    is_local: closure_type <= CLOSURE_ARG,
                    is_arg: closure_type == CLOSURE_ARG,
                    is_const: v & 8 != 0,
                    is_lexical: v & 0x10 != 0,
                    var_kind: ((v >> 5) & 0xf) as u8,
                }
            } else {
                let v8 = self.r.u8()?;
                let (is_local, is_arg) = (v8 & 1 != 0, v8 & 2 != 0);
                ClosureVar {
                    name,
                    var_idx,
                    closure_type: if !is_local {
                        CLOSURE_REF
                    } else if is_arg {
                        CLOSURE_ARG
                    } else {
                        CLOSURE_LOCAL
                    },
                    is_local,
                    is_arg,
                    is_const: v8 & 4 != 0,
                    is_lexical: v8 & 8 != 0,
                    var_kind: v8 >> 4,
                }
            });
        }
        let mut bytecode = self.r.bytes(byte_code_len)?.to_vec();
        let dialect = self.dialect.unwrap_or_else(|| detect_dialect(self.era, &bytecode, self.r.big_endian));
        self.patch_bytecode_atoms(&mut bytecode, dialect);
        if self.strict && self.bc_atom_oob {
            // the wrong release: the rest does not matter
            return self.err(WRONG_ATOMS);
        }

        let debug = if flags.has_debug {
            let filename = self.atom()?;
            let line_num = if self.era.is_2025() { 0 } else { self.leb_i32()? };
            let n = self.r.leb128_usize("pc2line length", MAX_BYTECODE_LEN)?;
            let pc2line = self.r.bytes(n)?.to_vec();
            let source = if self.era.is_2025() {
                let n = self.r.leb128_usize("source length", MAX_BYTECODE_LEN)?;
                Some(self.r.bytes(n)?.to_vec()).filter(|s| !s.is_empty())
            } else {
                None
            };
            Some(DebugInfo { filename, line_num, pc2line, source })
        } else {
            None
        };

        let mut func = Function {
            flags,
            js_mode,
            name,
            arg_count,
            var_count,
            defined_arg_count,
            stack_size,
            vardefs,
            closure_vars,
            bytecode,
            debug,
            cpool: Vec::with_capacity(cpool_count.min(4096)),
            index: 0,
            dialect,
            unreadable: false,
            clean: None,
        };
        for _ in 0..cpool_count {
            let v = self.value()?;
            if let Value::Function(child) = &v {
                if child.dialect.is_frida() && !func.dialect.is_frida() {
                    func.dialect = child.dialect;
                }
            }
            func.cpool.push(v);
        }
        Ok(func)
    }

    fn module(&mut self) -> PResult<Module> {
        let name = self.atom()?;
        let n = self.r.leb128_usize("module count", MAX_ITEMS)?;
        let (mut req_modules, mut attributes) = (Vec::new(), Vec::new());
        let recent = self.era >= Era::Q2025_09;
        for _ in 0..n {
            req_modules.push(self.atom()?);
            if recent {
                attributes.push(if let Value::Object(props) = self.value()? { props } else { Vec::new() });
            }
        }
        let n = self.r.leb128_usize("export count", MAX_ITEMS)?;
        let mut exports = Vec::new();
        for _ in 0..n {
            let export_type = self.r.u8()?;
            let var_idx = self.leb_i32()?;
            let local_name = if export_type == 0 { 0 } else { self.atom()? };
            let export_name = self.atom()?;
            exports.push(ExportEntry { export_type, var_idx, local_name, export_name });
        }
        let n = self.r.leb128_usize("star export count", MAX_ITEMS)?;
        let mut star_exports = Vec::new();
        for _ in 0..n {
            star_exports.push(self.leb_i32()?);
        }
        let n = self.r.leb128_usize("import count", MAX_ITEMS)?;
        let mut imports = Vec::new();
        for _ in 0..n {
            let var_idx = self.leb_i32()?;
            if recent {
                self.r.u8()?; // is_star: the namespace (`import * as`)
            }
            let import_name = self.atom()?;
            let req_module_idx = self.leb_i32()?;
            imports.push(ImportEntry { var_idx, import_name, req_module_idx });
        }
        // QuickJS 2021 wrote the body immediately after the imports.
        // Later releases insert a boolean (0/1), distinct from the function tag.
        let has_tla =
            if self.era < Era::Q2023 || (self.era == Era::Q2023 && self.r.peek_u8() == Some(TAG_FUNCTION_BYTECODE)) {
                false
            } else {
                self.r.u8()? != 0
            };
        let func = match self.value()? {
            Value::Function(f) => f,
            _ => return self.err("module body is not a function"),
        };
        Ok(Module { name, req_modules, attributes, exports, star_exports, imports, has_tla, func })
    }

    fn bignum(&mut self, tag: u8) -> PResult<Value> {
        let kind = match tag {
            TAG_BIG_INT => BigKind::Int,
            TAG_BIG_FLOAT => BigKind::Float,
            _ => BigKind::Decimal,
        };
        let e = self.r.sleb128()?;
        let neg = e & 1 != 0;
        let e = (e >> 1) as i64;
        let digits = match e {
            0 => "0".to_string(),
            1 => (if neg { "-Infinity" } else { "Infinity" }).to_string(),
            2 => "NaN".to_string(),
            _ => {
                let expn = if e >= 3 { e - 3 } else { e };
                let len = self.r.leb128_usize("big number length", MAX_STRING_LEN)?;
                if len == 0 {
                    return self.err("invalid big number length");
                }
                // (the length of a decimal is in digits, two per byte)
                let raw = self.r.bytes(if kind == BigKind::Decimal { len.div_ceil(2) } else { len })?;
                let bits = expn - (len as i64) * 8;
                let mut s = if kind == BigKind::Decimal {
                    let d = bigdecimal_digits(raw, len);
                    let shift = expn - len as i64;
                    if shift != 0 {
                        format!("{d}e{shift}")
                    } else {
                        d
                    }
                } else if kind == BigKind::Float && !(0..=MAX_DECIMAL_BITS).contains(&bits) {
                    // a fraction, or a long row of zeros
                    format!("0x{}p{bits}", hex_digits(raw.iter().rev().copied()))
                } else {
                    self.grow(bits.max(0) as u64 / 4)?;
                    bignum_to_decimal(raw, bits)
                };
                if neg && s != "0" {
                    s.insert(0, '-');
                }
                s
            }
        };
        Ok(Value::BigNum { kind, digits })
    }

    fn value(&mut self) -> PResult<Value> {
        if self.depth >= MAX_DEPTH {
            return self.err("values nested too deeply");
        }
        self.depth += 1;
        let v = self.value_inner();
        self.depth -= 1;
        v
    }

    /// A BigInt of QuickJS 2025 and later: two's complement, little endian.
    fn bigint_2025(&mut self) -> PResult<Value> {
        let len = self.r.leb128_usize("big number length", MAX_STRING_LEN)?;
        let raw = self.r.bytes(len)?;
        let digits = twos_complement_to_decimal(raw);
        Ok(Value::BigNum { kind: BigKind::Int, digits })
    }

    fn value_inner(&mut self) -> PResult<Value> {
        let tag = self.r.u8()?;
        let Some(tag) = self.era.tag(tag) else {
            return self.err("invalid QuickJS 2019 value tag");
        };
        if tag == TAG_BIG_INT && self.era.is_2025() {
            return self.bigint_2025();
        }
        Ok(match tag {
            TAG_NULL => Value::Null,
            TAG_UNDEFINED => Value::Undefined,
            TAG_BOOL_FALSE => Value::Bool(false),
            TAG_BOOL_TRUE => Value::Bool(true),
            TAG_INT32 => Value::Int32(self.r.sleb128()?),
            TAG_FLOAT64 => Value::Float64(f64::from_bits(self.r.u64()?)),
            TAG_STRING => Value::String(self.string()?),
            TAG_OBJECT => {
                self.add_obj_ref()?;
                let n = self.r.leb128_usize("property count", MAX_ITEMS)?;
                let mut props = Vec::new();
                for _ in 0..n {
                    let k = self.atom()?;
                    let v = self.value()?;
                    props.push((k, v));
                }
                Value::Object(props)
            }
            TAG_ARRAY | TAG_TEMPLATE_OBJECT => {
                self.add_obj_ref()?;
                let n = self.r.leb128_usize("array length", MAX_ITEMS)?;
                let mut items = Vec::new();
                for _ in 0..n {
                    items.push(self.value()?);
                }
                if tag == TAG_TEMPLATE_OBJECT {
                    let raw = self.value()?;
                    Value::Template { items, raw: Box::new(raw) }
                } else {
                    Value::Array(items)
                }
            }
            TAG_BIG_INT | TAG_BIG_FLOAT | TAG_BIG_DECIMAL => self.bignum(tag)?,
            TAG_FUNCTION_BYTECODE => {
                let mut f = self.function()?;
                self.func_count += 1;
                f.index = self.func_count;
                Value::Function(Box::new(f))
            }
            TAG_MODULE => Value::Module(Box::new(self.module()?)),
            TAG_TYPED_ARRAY => {
                let array_tag = self.r.u8()?;
                let len = self.r.leb128()?;
                let offset = self.r.leb128()?;
                self.add_obj_ref()?;
                let buffer = self.value()?;
                Value::TypedArray { array_tag, len, offset, buffer: Box::new(buffer) }
            }
            TAG_ARRAY_BUFFER | TAG_SHARED_ARRAY_BUFFER => {
                let n = self.r.leb128_usize("array buffer length", MAX_BYTECODE_LEN)?;
                if self.era == Era::Q2026 {
                    self.r.leb128()?; // max_byte_length (resizable buffers)
                }
                let data = if tag == TAG_SHARED_ARRAY_BUFFER && self.era.is_2025() {
                    // only the address of the shared memory is written
                    self.r.u64()?;
                    self.grow(n as u64)?;
                    vec![0; n]
                } else {
                    self.r.bytes(n)?.to_vec()
                };
                self.add_obj_ref()?;
                if tag == TAG_ARRAY_BUFFER {
                    Value::ArrayBuffer(data)
                } else {
                    Value::SharedArrayBuffer(data)
                }
            }
            TAG_DATE => {
                let v = self.value()?;
                self.add_obj_ref()?;
                Value::Date(Box::new(v))
            }
            TAG_OBJECT_VALUE => {
                let v = self.value()?;
                self.add_obj_ref()?;
                Value::ObjectValue(Box::new(v))
            }
            TAG_OBJECT_REFERENCE => {
                let idx = self.r.leb128()?;
                if idx as usize >= self.obj_refs {
                    return self.err("invalid object reference");
                }
                Value::ObjectReference(idx)
            }
            _ => return self.err(format!("unknown value tag {tag}")),
        })
    }
}

/// The number in little-endian two's complement.
pub(super) fn twos_complement_to_decimal(raw: &[u8]) -> String {
    if raw.last().map_or(true, |&b| b & 0x80 == 0) {
        return bignum_to_decimal(raw, 0);
    }
    let mut mag = raw.to_vec();
    let mut carry = true;
    for b in mag.iter_mut() {
        *b = !*b;
        if carry {
            (*b, carry) = b.overflowing_add(1);
        }
    }
    format!("-{}", bignum_to_decimal(&mag, 0))
}

/// Longer numbers are written in hexadecimal: the time that decimal digits
/// take grows with the square of their number.
const MAX_DECIMAL_BITS: i64 = 1 << 16;

/// Hexadecimal digits of the bytes, highest first, without leading zeros.
fn hex_digits(bytes: impl Iterator<Item = u8>) -> String {
    let mut out = String::new();
    for b in bytes {
        for d in [b >> 4, b & 0xf] {
            if d != 0 || !out.is_empty() {
                out.push(char::from_digit(d.into(), 16).unwrap());
            }
        }
    }
    if out.is_empty() {
        out.push('0');
    }
    out
}

/// libbf stores a finite number as `B * 2^shift` where B is the
/// little-endian integer formed by the mantissa bytes.  The result is a
/// JavaScript literal: `0x...` for a very long number.
pub(super) fn bignum_to_decimal(raw: &[u8], shift: i64) -> String {
    let mut limbs: Vec<u32> = vec![0; raw.len().div_ceil(4).max(1)];
    for (i, &b) in raw.iter().enumerate() {
        limbs[i / 4] |= (b as u32) << ((i % 4) * 8);
    }
    if shift > 0 {
        let (words, bits) = ((shift / 32) as usize, (shift % 32) as u32);
        if words > MAX_STRING_LEN {
            return "NaN".to_string();
        }
        let mut out = vec![0u32; limbs.len() + words + 1];
        for (i, &l) in limbs.iter().enumerate() {
            let v = (l as u64) << bits;
            out[i + words] |= v as u32;
            out[i + words + 1] |= (v >> 32) as u32;
        }
        limbs = out;
    } else if shift < 0 {
        let s = (-shift) as u64;
        let (words, bits) = ((s / 32) as usize, (s % 32) as u32);
        if words >= limbs.len() {
            limbs = vec![0];
        } else {
            let n = limbs.len() - words;
            let mut out = vec![0u32; n];
            for (i, o) in out.iter_mut().enumerate() {
                let mut v = limbs[i + words] as u64;
                if bits != 0 && i + words + 1 < limbs.len() {
                    v |= (limbs[i + words + 1] as u64) << 32;
                }
                *o = (v >> bits) as u32;
            }
            limbs = out;
        }
    }
    while limbs.len() > 1 && *limbs.last().unwrap() == 0 {
        limbs.pop();
    }
    if limbs.len() as i64 * 32 > MAX_DECIMAL_BITS {
        return format!("0x{}", hex_digits(limbs.iter().rev().flat_map(|l| l.to_be_bytes())));
    }
    let mut rev = Vec::new();
    while !(limbs.len() == 1 && limbs[0] == 0) {
        let mut rem = 0u64;
        for l in limbs.iter_mut().rev() {
            let cur = (rem << 32) | *l as u64;
            *l = (cur / 10) as u32;
            rem = cur % 10;
        }
        rev.push(b'0' + rem as u8);
        while limbs.len() > 1 && *limbs.last().unwrap() == 0 {
            limbs.pop();
        }
    }
    if rev.is_empty() {
        return "0".to_string();
    }
    rev.reverse();
    String::from_utf8(rev).unwrap()
}

/// Little-endian packed BCD mantissa of a big decimal (`count` digits) to a
/// digit string.
fn bigdecimal_digits(raw: &[u8], count: usize) -> String {
    let mut out = String::new();
    let len = raw.len();
    for i in (0..len).rev() {
        let hi = raw[i] >> 4;
        let lo = raw[i] & 0xf;
        let mut ds = Vec::new();
        if i != len - 1 || count % 2 == 0 {
            ds.push(hi);
        }
        ds.push(lo);
        for d in ds {
            if out.is_empty() && d == 0 {
                continue;
            }
            out.push((b'0' + d.min(9)) as char);
        }
    }
    if out.is_empty() {
        out.push('0');
    }
    out
}

fn propagate_frida(f: &mut Function) -> bool {
    let mut any = f.dialect.is_frida();
    for v in &mut f.cpool {
        if let Value::Function(c) = v {
            any |= propagate_frida(c);
        }
    }
    any
}

fn set_frida(f: &mut Function) {
    f.dialect = f.dialect.frida_variant();
    for v in &mut f.cpool {
        if let Value::Function(c) = v {
            set_frida(c);
        }
    }
}

const WRONG_ATOMS: &str = "atom table does not match the built-in atom flavour";

fn parse_with(buf: &[u8], flavor: Flavor, dialect: Option<Dialect>, strict: bool) -> PResult<Program> {
    parse_with_first(buf, flavor, flavor.first_atom(), dialect, strict, false)
}

fn parse_with_first(
    buf: &[u8],
    flavor: Flavor,
    first_atom: u32,
    dialect: Option<Dialect>,
    strict: bool,
    scan: bool,
) -> PResult<Program> {
    let mut p = Parser {
        r: Reader::new(buf),
        era: flavor.era(),
        atoms: AtomTable { user: Vec::new(), first_atom, flavor },
        blob_atom_count: 0,
        blob_atom_base: 0,
        blob_first: first_atom,
        max_user_ref: None,
        bc_atom_oob: false,
        strict,
        dialect,
        obj_refs: 0,
        func_count: 0,
        depth: 0,
        growth: 0,
    };
    let mut values = Vec::new();
    let mut version = 0;
    let mut size = 0;
    while let Some(b) = p.r.peek_u8() {
        // Anything that does not start with a version byte is trailing data.
        if !is_version_byte(b) {
            break;
        }
        // (what is not another blob must leave no trace)
        let before = (p.atoms.user.len(), p.r.big_endian, p.obj_refs, p.func_count);
        let undo = |p: &mut Parser| {
            p.atoms.user.truncate(before.0);
            (p.r.big_endian, p.obj_refs, p.func_count) = (before.1, before.2, before.3);
        };
        let blob = p.atom_table().and_then(|ver| p.value().map(|v| (ver, v)));
        let (ver, v) = match blob {
            Ok((ver, v)) if values.is_empty() || p.r.big_endian == before.1 => (ver, v),
            Ok(_) => {
                undo(&mut p);
                break;
            }
            Err(e) => {
                if values.is_empty() || strict && p.bc_atom_oob && !scan {
                    return Err(e);
                }
                undo(&mut p);
                break;
            }
        };
        // Every atom of a blob's table is referenced at least once, so the
        // highest user atom index must be count - 1.  A mismatch means the
        // built-in atom table guess is wrong.
        if strict && p.blob_atom_count > 0 && p.max_user_ref != Some(p.blob_atom_count - 1) {
            if scan && !values.is_empty() {
                // data after the blob that happens to parse (memory dumps)
                undo(&mut p);
                break;
            }
            return p.err(WRONG_ATOMS);
        }
        version = ver;
        values.push(v);
        size = p.r.pos();
    }
    if values.is_empty() {
        return Err(ParseError { msg: "no byte code found".into(), offset: 0 });
    }
    for v in &mut values {
        let f = match v {
            Value::Function(f) => f,
            Value::Module(m) => &mut m.func,
            _ => continue,
        };
        if dialect.is_none() && propagate_frida(f) {
            set_frida(f);
        }
    }
    Ok(Program {
        atoms: p.atoms,
        values,
        big_endian: p.r.big_endian,
        obj_refs: p.obj_refs,
        version,
        size,
        consistent: strict && dialect.is_some(),
        july_or_september: false,
        unclear_typeof: false,
        written: Default::default(),
    })
}

/// Parse every blob of a byte code file.  The built-in atom flavour is
/// detected automatically unless `force` is given.
pub fn parse_program(buf: &[u8], force: Option<Flavor>) -> PResult<Program> {
    // The parser is recursive: run it on a thread with a generous stack so
    // that MAX_DEPTH levels of nesting fit even in debug builds.
    std::thread::scope(|sc| {
        std::thread::Builder::new()
            .stack_size(PARSER_STACK)
            .spawn_scoped(sc, || parse_program_inner(buf, force))
            .map_err(|e| ParseError { msg: format!("cannot start parser thread: {e}"), offset: 0 })?
            .join()
            .unwrap_or_else(|_| Err(ParseError { msg: "internal parser error".into(), offset: 0 }))
    })
}

const PARSER_STACK: usize = 256 * 1024 * 1024;

#[test]
fn module_with_and_without_top_level_await_field() {
    for tla in [None, Some(0), Some(1)] {
        let mut bytes = vec![2, 1, 2, b'm', TAG_MODULE, 0xbe, 3, 0, 0, 0, 0];
        bytes.extend(tla);
        bytes.extend([TAG_FUNCTION_BYTECODE, 0, 2, 3, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0x29]);
        let p = parse_program(&bytes, Some(Flavor::OldFrida)).unwrap();
        assert!(matches!(&p.values[0], Value::Module(m) if m.has_tla == (tla == Some(1))));
        assert_eq!(p.size, bytes.len());
    }
}

/// The atom flavours to try: `--vanilla` / `--frida` keep the stock or the
/// Frida tables of every release.
fn flavors_to_try(force: Option<Flavor>) -> &'static [Flavor] {
    const VANILLA: [Flavor; 10] = [
        Flavor::Vanilla,
        Flavor::OldVanilla,
        Flavor::Vanilla2025_04,
        Flavor::Vanilla2025_09,
        Flavor::Vanilla2026,
        Flavor::Vanilla2019,
        Flavor::Vanilla2020_04,
        Flavor::Vanilla2020_09,
        Flavor::Vanilla2020_01,
        Flavor::Vanilla2020_07,
    ];
    const FRIDA: [Flavor; 4] = [Flavor::Frida, Flavor::OldFrida, Flavor::Frida2020_09, Flavor::Frida2026];
    match force {
        Some(Flavor::Vanilla2019) => &[Flavor::Vanilla2019],
        Some(Flavor::Vanilla2020_01) => &[Flavor::Vanilla2020_01],
        Some(Flavor::Vanilla2020_04) => &[Flavor::Vanilla2020_04],
        Some(Flavor::Vanilla2020_07) => &[Flavor::Vanilla2020_07],
        Some(Flavor::Vanilla2020_09) => &[Flavor::Vanilla2020_09],
        Some(f) if f.is_frida() => &FRIDA,
        Some(_) => &VANILLA,
        None => &Flavor::ALL,
    }
}

fn parse_program_inner(buf: &[u8], force: Option<Flavor>) -> PResult<Program> {
    // A file comes from one runtime: one built-in atom table and one opcode
    // numbering.  Every user atom is referenced at least once, so only the
    // right combination makes the atom references line up exactly (see
    // `parse_with`); stock QuickJS is tried first.
    let flavors = flavors_to_try(force);
    if let [fl] = flavors {
        return parse_with(buf, *fl, Some(fl.candidates()[0]), true);
    }
    if let Some(p) = parse_consistent(buf, flavors, false) {
        return Ok(p);
    }
    best_effort(buf, flavors)
}

/// Nothing is fully consistent (unusual runtime, damaged file): the release
/// that comes closest.
fn best_effort(buf: &[u8], flavors: &[Flavor]) -> PResult<Program> {
    let version = buf.first().copied().unwrap_or(0);
    let flavors: Vec<Flavor> = flavors.iter().copied().filter(|f| f.era().accepts_version(version)).collect();
    // opcodes that differ from function to function
    if let Some(p) = flavors.iter().find_map(|&fl| parse_with(buf, fl, None, true).ok()) {
        return Ok(p);
    }
    let mut best = None;
    let mut error = ParseError { msg: "no byte code found".into(), offset: 0 };
    for &fl in &flavors {
        for d in fl.candidates() {
            match parse_with(buf, fl, Some(*d), false) {
                // (the tag of a script is that of an array in other releases)
                Ok(p) if !matches!(p.values[0], Value::Function(_) | Value::Module(_)) => {}
                Ok(p) => {
                    let (eval, score) = dialect_score(&p);
                    let score = (eval, unknown_atoms(&p) == 0, score);
                    if best.as_ref().map_or(true, |(s, _)| score > *s) {
                        best = Some((score, p));
                    }
                }
                // the one that got furthest knows the format
                Err(e) if e.offset > error.offset => error = e,
                Err(_) => {}
            }
        }
    }
    best.map(|(_, p)| p).ok_or(error)
}

/// Instructions that name an atom the file does not have.
fn unknown_atoms(p: &Program) -> usize {
    let mut n = 0;
    for f in p.functions() {
        let mut pc = 0;
        while pc < f.bytecode.len() {
            let info = f.dialect.info(f.bytecode[pc]);
            if info.size == 0 || pc + info.size as usize > f.bytecode.len() {
                break;
            }
            if takes_atom(info.fmt) {
                let atom = rd_u32(&f.bytecode[pc + 1..], p.big_endian);
                n += usize::from(matches!(p.atoms.resolve(atom), AtomRef::Invalid(_)));
            }
            pc += info.size as usize;
        }
    }
    n
}

/// The best fully consistent reading of `buf` (see `parse_program_inner`).
fn parse_consistent(buf: &[u8], flavors: &[Flavor], scan: bool) -> Option<Program> {
    // Retain only the best reading, even for large ambiguous inputs.
    let mut best = None;
    for &fl in flavors {
        if !fl.era().accepts_version(*buf.first()?) {
            continue;
        }
        for d in fl.candidates() {
            if let Ok(p) = parse_with_first(buf, fl, fl.first_atom(), Some(*d), true, scan) {
                let score = dialect_score(&p);
                if best.as_ref().map_or(true, |(s, _)| score > *s) {
                    best = Some((score, p));
                }
            }
        }
    }
    let mut p = best?.1;
    let signs = EarlySigns::of(&p);
    let early = matches!(p.atoms.flavor, Flavor::Vanilla2020_07 | Flavor::Vanilla2020_09);
    p.july_or_september = early && flavors.len() > 1 && signs.july == 0 && signs.september == 0;
    p.unclear_typeof = p.july_or_september && signs.shared > 0;
    Some(p)
}

/// Cheap structural test for a byte code blob at the start of `b`: version
/// byte, atom table of well-formed strings, then a function or module tag.
fn looks_like_blob(b: &[u8]) -> bool {
    fn leb(b: &[u8], pos: &mut usize) -> Option<u64> {
        let mut v = 0u64;
        for k in 0..5 {
            let x = *b.get(*pos)?;
            *pos += 1;
            v |= ((x & 0x7f) as u64) << (7 * k);
            if x & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    if !b.first().is_some_and(|&v| is_version_byte(v)) {
        return false;
    }
    let mut pos = 1;
    let Some(n) = leb(b, &mut pos) else { return false };
    // without atoms nothing can be checked: random data would pass
    if n == 0 || n > MAX_ATOMS as u64 {
        return false;
    }
    // the atoms of a file differ from each other, unlike what the same bytes
    // over and over make: reading that to the end from every offset takes
    // very long
    let (mut seen, mut repeated) = (HashMap::new(), 0);
    for k in 0..n {
        let start = pos;
        let Some(v) = leb(b, &mut pos) else { return false };
        let len = (v >> 1) as usize;
        if len > MAX_STRING_LEN {
            return false;
        }
        pos += if v & 1 != 0 { len * 2 } else { len };
        if pos > b.len() {
            return false;
        }
        let atom = &b[start..pos];
        // (their first bytes find most of the same ones)
        if k >= 16 && seen.insert(&atom[..atom.len().min(16)], atom) == Some(atom) {
            repeated += 1;
            if repeated > 16 + seen.len() {
                return false;
            }
        }
    }
    match b[0] & !0x40 {
        1 => matches!(b.get(pos), Some(13..=15)),
        4 | 5 => matches!(b.get(pos), Some(12 | 13)),
        _ => matches!(b.get(pos), Some(&(TAG_FUNCTION_BYTECODE | TAG_MODULE))),
    }
}

/// A byte code program found inside a larger buffer (a memory dump).
pub struct Found {
    pub offset: usize,
    pub program: Program,
}

/// Find every byte code program in `buf` (memory dumps, unpacked binaries).
/// Only fully consistent readings count, so random data that happens to
/// parse is rejected.
pub fn scan_programs(buf: &[u8], force: Option<Flavor>) -> Vec<Found> {
    scan_inner(buf, force, false)
}

/// `-c` prefers QBCF wrappers and stops at the first validated program.
pub fn first_embedded(buf: &[u8], force: Option<Flavor>) -> Option<Found> {
    scan_inner(buf, force, true).pop()
}

fn scan_inner(buf: &[u8], force: Option<Flavor>, first_only: bool) -> Vec<Found> {
    let flavors = flavors_to_try(force);
    let run = || {
        let candidate = |offset: usize| {
            let bytes = buf.get(offset..)?;
            if !looks_like_blob(bytes) {
                return None;
            }
            let program = parse_consistent(bytes, flavors, true)?;
            // Tag numbers overlap with template arrays in other releases.
            match program.values.first()? {
                Value::Function(_) | Value::Module(_) => Some(Found { offset, program }),
                _ => None,
            }
        };
        if first_only {
            for (i, magic) in buf.windows(4).enumerate() {
                if magic == super::QBCF_MAGIC {
                    for header in [12, 4, 8, 16, 20, 24] {
                        if let Some(found) = candidate(i + header) {
                            return vec![found];
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        let mut off = 0;
        while off < buf.len() {
            if let Some(found) = candidate(off) {
                off += found.program.size;
                out.push(found);
                if first_only {
                    break;
                }
            } else {
                off += 1;
            }
        }
        out
    };
    std::thread::scope(|sc| {
        std::thread::Builder::new()
            .stack_size(PARSER_STACK)
            .spawn_scoped(sc, run)
            .ok()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    })
}

/// How cleanly every function decodes under the dialect it was read with.
fn dialect_score(p: &Program) -> (bool, i64) {
    // Different releases can share JS_ATOM_END but assign different
    // indices to built-ins. qjsc names the outer script/module <eval>.
    let functions = p.functions();
    let eval = functions.last().is_some_and(|f| p.atoms.flavor.builtin(f.name) == Some("<eval>"));
    let score: i64 = functions
        .iter()
        .map(|f| super::opcodes::score_body(f.dialect, &f.bytecode, p.big_endian, Some(f)) as i64)
        .sum();
    let signs = EarlySigns::of(p);
    let against = match p.atoms.flavor {
        Flavor::Vanilla2020_07 => signs.september,
        Flavor::Vanilla2020_09 => signs.july,
        _ => 0,
    };
    (eval, score - 1000 * against)
}

/// The releases of July and September 2020 have the same atoms and, except
/// for the last ones, the same opcodes.  0xf5 is `typeof x === "function"` in
/// the first and `typeof x === "undefined"` in the second.  These count the
/// instructions that only one of the two compilers writes.
#[derive(Default)]
struct EarlySigns {
    july: i64,
    september: i64,
    /// Uses of opcode 0xf5.
    shared: usize,
}

impl EarlySigns {
    fn of(p: &Program) -> EarlySigns {
        let mut signs = EarlySigns::default();
        if !matches!(p.atoms.flavor, Flavor::Vanilla2020_07 | Flavor::Vanilla2020_09) {
            return signs;
        }
        for f in p.functions() {
            let bc = &f.bytecode;
            let (mut pos, mut last) = (0, ["", ""]);
            while pos < bc.len() {
                let info = f.dialect.info(bc[pos]);
                let atom = bc.get(pos + 1..pos + 5).map_or(0, |b| super::reader::rd_u32(b, p.big_endian));
                match (last, info.name) {
                    // `typeof x == "undefined"` was `x === void 0`
                    ([_, "get_var_undef"], "undefined" | "is_undefined") => signs.july += 1,
                    ([_, "typeof"], "push_atom_value") if p.atoms.flavor.builtin(atom) == Some("undefined") => {
                        signs.september += 1
                    }
                    // `for (x of y)` with a variable of an outer function
                    ([a, "rot3l"], "put_ref_value") if a.starts_with("make_") => signs.july += 1,
                    _ => {}
                }
                signs.shared += usize::from(bc[pos] == 0xf5);
                signs.september += i64::from(bc[pos] == 0xf6);
                last = [last[1], info.name];
                pos += (info.size as usize).max(1);
            }
        }
        signs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bignum_digits() {
        // 2^64 = 0x1_0000_0000_0000_0000: mantissa byte 0x80 with shift 57
        assert_eq!(bignum_to_decimal(&[0x80], 57), "18446744073709551616");
        assert_eq!(bignum_to_decimal(&[0x05], 0), "5");
        assert_eq!(bignum_to_decimal(&[0x80], -7), "1");
    }

    #[test]
    fn bigdecimal() {
        assert_eq!(bigdecimal_digits(&[0x45, 0x23, 0x01], 5), "12345");
        assert_eq!(bigdecimal_digits(&[0x34, 0x12], 4), "1234");
        assert_eq!(bigdecimal_digits(&[0x00], 1), "0");
    }

    /// `v` as the only constant of a script, in the format of 2024 (version
    /// 2) or 2025 (version 4).
    fn constant(version: u8, v: &[u8]) -> PResult<Program> {
        let tag = if version == 2 { TAG_FUNCTION_BYTECODE } else { 12 };
        let mut bytes = vec![version, 0, tag, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0x29];
        bytes.extend(v);
        parse_program(&bytes, None)
    }

    fn number(version: u8, v: &[u8]) -> String {
        match &constant(version, v).unwrap().functions()[0].cpool[0] {
            Value::BigNum { digits, .. } => digits.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn numbers_of_the_bignum_extension() {
        // what qjsc -fbignum writes for 15m, 1234m, -1.5m and 0x1.8p0l
        assert_eq!(number(2, &[TAG_BIG_DECIMAL, 0x14, 2, 0x15]), "15");
        assert_eq!(number(2, &[TAG_BIG_DECIMAL, 0x1c, 4, 0x34, 0x12]), "1234");
        assert_eq!(number(2, &[TAG_BIG_DECIMAL, 0x12, 2, 0x15]), "-15e-1");
        assert_eq!(number(2, &[TAG_BIG_DECIMAL, 0x18, 3, 0x23, 0x01]), "123");
        assert_eq!(number(2, &[TAG_BIG_FLOAT, 0x10, 1, 0xc0]), "0xc0p-7");
    }

    #[test]
    fn long_big_numbers_take_no_time() {
        // 2^999999 and 2^(2^29) in a few bytes: decimal digits take forever
        let power = |n: u32| {
            let mut v = vec![TAG_BIG_INT];
            let mut e = (n + 1 + 3) << 2;
            while e >= 0x80 {
                v.push(e as u8 | 0x80);
                e >>= 7;
            }
            v.extend([e as u8, 1, 0x80]);
            v
        };
        assert_eq!(number(2, &power(999_999)), format!("0x8{}", "0".repeat(249_999)));
        assert!(constant(2, &power((1 << 29) - 5)).is_err());
        // a megabyte of two's complement
        let mut v = vec![TAG_BIG_INT, 0x80, 0x80, 0x40];
        v.resize(4 + (1 << 20), 0x11);
        assert_eq!(number(4, &v), format!("0x{}", "1".repeat(2 << 20)));
    }

    #[test]
    fn json_modules_count_atoms_from_one() {
        // {"a": [1], "b": null}, as qjsc 2025-09-13 writes it before the module that imports it
        let bytes = [5, 2, 2, b'a', 2, b'b', 8, 2, 2, 9, 1, 5, 2, 4, 1];
        let p = parse_program(&bytes, None).unwrap();
        let Value::Object(props) = &p.values[0] else { panic!() };
        assert_eq!(props.iter().map(|(k, _)| p.atoms.text(*k)).collect::<Vec<_>>(), ["a", "b"]);
        assert!(p.consistent && p.size == bytes.len());
    }

    #[test]
    fn shared_memory_is_limited() {
        // 64 MB each, in 14 bytes
        let mut v = vec![9, 100];
        for _ in 0..100 {
            v.extend([16, 0x80, 0x80, 0x80, 0x20, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        assert_eq!(constant(4, &v).unwrap_err().msg, "values too large");
    }

    #[test]
    fn what_follows_a_program_does_not_change_it() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/04_classes.bin")).unwrap();
        let want = crate::disasm::disasm_text(&parse_program(&bytes, None).unwrap());
        // 'A' and 'B' are also the version byte of a big-endian file
        for tail in ["A", "B", "AB", "A\x01\x02a", "\x02\x01\x02a", "\x05", "B\x02\x02a\x02b\x0e"] {
            let file = [&bytes, tail.as_bytes()].concat();
            let p = parse_program(&file, None).unwrap();
            assert!(!p.big_endian && p.size == bytes.len(), "{tail:?}");
            assert_eq!(crate::disasm::disasm_text(&p), want, "{tail:?}");
            assert_eq!(p.atoms.user.len(), 10, "{tail:?}");
            let found = scan_programs(&file, None);
            assert!(found.len() == 1 && !found[0].program.big_endian, "{tail:?}");
        }
    }

    #[test]
    fn empty_input_is_error() {
        assert!(parse_program(&[], None).is_err());
        assert!(parse_program(&[2, 0], None).is_err());
    }

    #[test]
    fn deep_nesting_is_rejected() {
        // version 2, no atoms, then 1000 nested single-element arrays
        let mut buf = vec![2u8, 0];
        for _ in 0..1000 {
            buf.extend_from_slice(&[TAG_ARRAY, 1]);
        }
        buf.push(TAG_NULL);
        let e = parse_program(&buf, None).unwrap_err();
        assert!(e.msg.contains("deeply"), "{e}");
    }
}
