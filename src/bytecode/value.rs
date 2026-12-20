//! Parser for the QuickJS object serialisation format (`JS_WriteObject`).

use super::jsstring::JsString;
use super::opcodes::{detect_dialect, Dialect, Fmt, ATOMS_FRIDA, ATOMS_OLD_FRIDA, ATOMS_OLD_VANILLA, ATOMS_VANILLA};
use super::reader::{rd_u32, wr_u32, PResult, ParseError, Reader};

pub const MAX_ATOMS: usize = 1 << 20;
pub const MAX_CPOOL: usize = 1 << 20;
pub const MAX_BYTECODE_LEN: usize = 64 * 1024 * 1024;
pub const MAX_STRING_LEN: usize = 16 * 1024 * 1024;
pub const MAX_OBJ_REFS: usize = 1 << 20;
pub const MAX_ITEMS: usize = 1 << 24;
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
}

impl Flavor {
    pub fn name(self) -> &'static str {
        match self {
            Flavor::Vanilla => "vanilla",
            Flavor::Frida => "frida",
            Flavor::OldVanilla => "vanilla-2023",
            Flavor::OldFrida => "frida-2023",
        }
    }

    /// Atom flavour and opcode numberings of the same QuickJS release.
    pub(crate) fn candidates(self) -> [Dialect; 2] {
        match self {
            Flavor::Vanilla | Flavor::Frida => [Dialect::Vanilla, Dialect::Frida],
            Flavor::OldVanilla | Flavor::OldFrida => [Dialect::OldVanilla, Dialect::OldFrida],
        }
    }

    pub(crate) fn table(self) -> &'static [&'static str] {
        match self {
            Flavor::Vanilla => &ATOMS_VANILLA,
            Flavor::Frida => &ATOMS_FRIDA,
            Flavor::OldVanilla => &ATOMS_OLD_VANILLA,
            Flavor::OldFrida => &ATOMS_OLD_FRIDA,
        }
    }

    /// A QuickJS 2023-12-09 (or earlier) atom set.
    pub fn is_old(self) -> bool {
        matches!(self, Flavor::OldVanilla | Flavor::OldFrida)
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

    /// True when the atom resolves to a real name.
    pub fn is_valid(&self, atom: u32) -> bool {
        !matches!(self.resolve(atom), AtomRef::Invalid(_))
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
    pub backtrace_barrier: bool,
    pub is_direct_or_indirect_eval: bool,
}

#[derive(Clone, Debug)]
pub struct VarDef {
    pub name: u32,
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
    pub is_local: bool,
    pub is_arg: bool,
    pub is_const: bool,
    pub is_lexical: bool,
    pub var_kind: u8,
}

#[derive(Clone, Debug)]
pub struct DebugInfo {
    pub filename: u32,
    pub line_num: i32,
    pub pc2line: Vec<u8>,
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
    matches!(b & 0x3f, 1 | 2)
}

struct Parser<'a> {
    r: Reader<'a>,
    atoms: AtomTable,
    blob_atom_count: u32,
    blob_atom_base: u32,
    max_user_ref: Option<u32>,
    /// A byte code atom operand points past the blob's atom table.
    bc_atom_oob: bool,
    obj_refs: usize,
    func_count: usize,
    depth: usize,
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
        self.r.big_endian = version & 0x40 != 0;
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
        let first = self.atoms.first_atom;
        if idx < first {
            return Ok(idx);
        }
        let rel = idx - first;
        if rel >= self.blob_atom_count {
            return self.err("atom index out of range");
        }
        self.max_user_ref = Some(self.max_user_ref.map_or(rel, |m| m.max(rel)));
        Ok(first + self.blob_atom_base + rel)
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
            if matches!(info.fmt, Fmt::atom | Fmt::atom_u8 | Fmt::atom_u16 | Fmt::atom_label_u8 | Fmt::atom_label_u16) {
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
            backtrace_barrier: bit(11),
            is_direct_or_indirect_eval: bit(12),
        };
        let js_mode = self.r.u8()?;
        let name = self.atom()?;
        let arg_count = self.leb_u16()?;
        let var_count = self.leb_u16()?;
        let defined_arg_count = self.leb_u16()?;
        let stack_size = self.leb_u16()?;
        let closure_var_count = self.r.leb128_usize("closure variable count", MAX_ITEMS)?;
        let cpool_count = self.r.leb128_usize("constant pool size", MAX_CPOOL)?;
        let byte_code_len = self.r.leb128_usize("byte code length", MAX_BYTECODE_LEN)?;
        let local_count = self.r.leb128_usize("local count", MAX_ITEMS)?;

        let mut vardefs = Vec::with_capacity(local_count.min(4096));
        for _ in 0..local_count {
            let name = self.atom()?;
            let scope_level = self.leb_i32()?;
            let scope_next = self.leb_i32()?.wrapping_sub(1);
            let v8 = self.r.u8()?;
            vardefs.push(VarDef {
                name,
                scope_level,
                scope_next,
                var_kind: v8 & 0xf,
                is_const: v8 & 0x10 != 0,
                is_lexical: v8 & 0x20 != 0,
                is_captured: v8 & 0x40 != 0,
            });
        }
        let mut closure_vars = Vec::with_capacity(closure_var_count.min(4096));
        for _ in 0..closure_var_count {
            let name = self.atom()?;
            let var_idx = self.leb_i32()?;
            let v8 = self.r.u8()?;
            closure_vars.push(ClosureVar {
                name,
                var_idx,
                is_local: v8 & 1 != 0,
                is_arg: v8 & 2 != 0,
                is_const: v8 & 4 != 0,
                is_lexical: v8 & 8 != 0,
                var_kind: v8 >> 4,
            });
        }
        let mut bytecode = self.r.bytes(byte_code_len)?.to_vec();
        let dialect = self.dialect.unwrap_or_else(|| detect_dialect(&bytecode, self.r.big_endian));
        self.patch_bytecode_atoms(&mut bytecode, dialect);

        let debug = if flags.has_debug {
            let filename = self.atom()?;
            let line_num = self.leb_i32()?;
            let n = self.r.leb128_usize("pc2line length", MAX_BYTECODE_LEN)?;
            let pc2line = self.r.bytes(n)?.to_vec();
            Some(DebugInfo { filename, line_num, pc2line })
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
        let mut req_modules = Vec::new();
        for _ in 0..n {
            req_modules.push(self.atom()?);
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
            let import_name = self.atom()?;
            let req_module_idx = self.leb_i32()?;
            imports.push(ImportEntry { var_idx, import_name, req_module_idx });
        }
        let has_tla = self.r.u8()? != 0;
        let func = match self.value()? {
            Value::Function(f) => f,
            _ => return self.err("module body is not a function"),
        };
        Ok(Module { name, req_modules, exports, star_exports, imports, has_tla, func })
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
                let raw = self.r.bytes(len)?;
                let mut s = if kind == BigKind::Decimal {
                    let d = bigdecimal_digits(raw);
                    let shift = expn - len as i64;
                    if shift != 0 {
                        format!("{d}e{shift}")
                    } else {
                        d
                    }
                } else {
                    bignum_to_decimal(raw, expn - (len as i64) * 8)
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

    fn value_inner(&mut self) -> PResult<Value> {
        let tag = self.r.u8()?;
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
                let data = self.r.bytes(n)?.to_vec();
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

/// libbf stores a finite number as `B * 2^shift` where B is the
/// little-endian integer formed by the mantissa bytes.
fn bignum_to_decimal(raw: &[u8], shift: i64) -> String {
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

/// Little-endian packed BCD mantissa of a big decimal to a digit string.
fn bigdecimal_digits(raw: &[u8]) -> String {
    let mut out = String::new();
    let len = raw.len();
    for i in (0..len).rev() {
        let hi = raw[i] >> 4;
        let lo = raw[i] & 0xf;
        let mut ds = Vec::new();
        if i != len - 1 || len % 2 == 0 {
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
    if !f.dialect.is_frida() {
        f.dialect = if f.dialect.is_old() { Dialect::OldFrida } else { Dialect::Frida };
    }
    for v in &mut f.cpool {
        if let Value::Function(c) = v {
            set_frida(c);
        }
    }
}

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
        atoms: AtomTable { user: Vec::new(), first_atom, flavor },
        blob_atom_count: 0,
        blob_atom_base: 0,
        max_user_ref: None,
        bc_atom_oob: false,
        dialect,
        obj_refs: 0,
        func_count: 0,
        depth: 0,
    };
    let mut values = Vec::new();
    let mut version = 0;
    let mut first_err: Option<ParseError> = None;
    let mut size = 0;
    while let Some(b) = p.r.peek_u8() {
        // Anything that does not start with a version byte is trailing data.
        if !is_version_byte(b) {
            break;
        }
        let blob = p.atom_table().and_then(|ver| p.value().map(|v| (ver, v)));
        let (ver, v) = match blob {
            Ok(x) => x,
            Err(e) => {
                if values.is_empty() {
                    return Err(e);
                }
                first_err.get_or_insert(e);
                break;
            }
        };
        // Every atom of a blob's table is referenced at least once, so the
        // highest user atom index must be count - 1.  A mismatch means the
        // built-in atom table guess is wrong.
        if strict && p.blob_atom_count > 0 && (p.bc_atom_oob || p.max_user_ref != Some(p.blob_atom_count - 1)) {
            if scan && !values.is_empty() {
                // data after the blob that happens to parse (memory dumps)
                break;
            }
            return p.err("atom table does not match the built-in atom flavour");
        }
        version = ver;
        values.push(v);
        size = p.r.pos();
    }
    if values.is_empty() {
        return Err(first_err.unwrap_or(ParseError { msg: "no byte code found".into(), offset: 0 }));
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
    Ok(Program { atoms: p.atoms, values, big_endian: p.r.big_endian, obj_refs: p.obj_refs, version, size })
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

fn parse_program_inner(buf: &[u8], force: Option<Flavor>) -> PResult<Program> {
    // A file comes from one runtime: one built-in atom table and one opcode
    // numbering.  Every user atom is referenced at least once, so only the
    // right combination makes the atom references line up exactly (see
    // `parse_with`); stock QuickJS is tried first.
    let flavors: &[Flavor] = match force {
        Some(Flavor::Vanilla | Flavor::OldVanilla) => &[Flavor::Vanilla, Flavor::OldVanilla],
        Some(Flavor::Frida | Flavor::OldFrida) => &[Flavor::Frida, Flavor::OldFrida],
        None => &[Flavor::Vanilla, Flavor::Frida, Flavor::OldVanilla, Flavor::OldFrida],
    };
    if let Some(p) = parse_consistent(buf, flavors, false) {
        return Ok(p);
    }
    // Nothing is fully consistent (unusual runtime, damaged file): best
    // effort with per-function dialect detection.
    let fl = match force {
        Some(Flavor::OldVanilla) => Flavor::Vanilla,
        Some(Flavor::OldFrida) => Flavor::Frida,
        other => other.unwrap_or(Flavor::Vanilla),
    };
    let first = parse_with(buf, fl, None, true);
    if first.is_ok() || force.is_some() {
        return first.or_else(|_| parse_with(buf, fl, None, false));
    }
    if let Ok(p) = parse_with(buf, Flavor::Frida, None, true) {
        return Ok(p);
    }
    parse_with(buf, Flavor::Vanilla, None, false).or(first)
}

/// The best fully consistent reading of `buf` (see `parse_program_inner`).
fn parse_consistent(buf: &[u8], flavors: &[Flavor], scan: bool) -> Option<Program> {
    let mut consistent: Vec<Program> = Vec::new();
    for &fl in flavors {
        for d in fl.candidates() {
            if let Ok(p) = parse_with_first(buf, fl, fl.first_atom(), Some(d), true, scan) {
                consistent.push(p);
            }
        }
    }
    // Several candidates: keep the one whose instructions decode best.
    let best = (0..consistent.len()).max_by_key(|&k| (dialect_score(&consistent[k]), usize::MAX - k))?;
    Some(consistent.swap_remove(best))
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
    for _ in 0..n {
        let Some(v) = leb(b, &mut pos) else { return false };
        let len = (v >> 1) as usize;
        if len > MAX_STRING_LEN {
            return false;
        }
        pos += if v & 1 != 0 { len * 2 } else { len };
        if pos > b.len() {
            return false;
        }
    }
    matches!(b.get(pos), Some(&(TAG_FUNCTION_BYTECODE | TAG_MODULE)))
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
    let flavors: &[Flavor] = match force {
        Some(Flavor::Vanilla | Flavor::OldVanilla) => &[Flavor::Vanilla, Flavor::OldVanilla],
        Some(Flavor::Frida | Flavor::OldFrida) => &[Flavor::Frida, Flavor::OldFrida],
        None => &[Flavor::Vanilla, Flavor::Frida, Flavor::OldVanilla, Flavor::OldFrida],
    };
    let run = || {
        let mut out = Vec::new();
        let mut off = 0;
        while off < buf.len() {
            if looks_like_blob(&buf[off..]) {
                if let Some(p) = parse_consistent(&buf[off..], flavors, true) {
                    if p.size > 0 {
                        let next = off + p.size;
                        out.push(Found { offset: off, program: p });
                        off = next;
                        continue;
                    }
                }
            }
            off += 1;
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
fn dialect_score(p: &Program) -> i64 {
    p.functions().iter().map(|f| super::opcodes::score_walk(f.dialect, &f.bytecode, p.big_endian) as i64).sum()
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
        assert_eq!(bigdecimal_digits(&[0x45, 0x23, 0x01]), "12345");
        assert_eq!(bigdecimal_digits(&[0x00]), "0");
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
