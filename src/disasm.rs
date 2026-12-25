//! Assembly-style listing and JSON dump of a parsed program.

use std::fmt::Write as _;

use serde_json::{json, Map, Value as Json};

use crate::bytecode::jsstring::JsString;
use crate::bytecode::numfmt::js_number;
use crate::bytecode::opcodes::{label_target, Fmt, OpInfo};
use crate::bytecode::reader::{rd_u16, rd_u32};
use crate::bytecode::value::{AtomTable, BigKind, Function, Module, Program, Value};

fn control(c: char) -> String {
    match c {
        '\n' => "\\n".into(),
        '\r' => "\\r".into(),
        '\t' => "\\t".into(),
        '\u{8}' => "\\b".into(),
        '\u{c}' => "\\f".into(),
        c => format!("\\x{:02x}", c as u32),
    }
}

/// An atom in a listing, where every item has one line.
fn atom_text(atoms: &AtomTable, atom: u32) -> String {
    let text = atoms.text(atom);
    if text.contains(char::is_control) {
        text.chars().map(|c| if c.is_control() { control(c) } else { c.into() }).collect()
    } else {
        text
    }
}

fn func_kind_str(kind: u8) -> &'static str {
    match kind {
        1 => "function*",
        2 => "async function",
        3 => "async function*",
        _ => "function",
    }
}

/// Function name for listings.
fn func_name(atoms: &AtomTable, f: &Function) -> String {
    if f.name == 0 {
        "<anonymous>".into()
    } else {
        atom_text(atoms, f.name)
    }
}

/// Quote a string the way the listing shows constants.
fn quote_listing(s: &JsString) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            Err(u) => {
                let _ = write!(out, "\\u{u:04x}");
            }
            Ok('"') => out.push_str("\\\""),
            Ok('\\') => out.push_str("\\\\"),
            Ok(c) if c.is_control() => out.push_str(&control(c)),
            Ok(c) => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Short literal-like rendering of a value (constant pool listing).
pub fn format_value(atoms: &AtomTable, v: &Value, depth: usize, max_depth: usize) -> String {
    if depth > max_depth {
        return "...".into();
    }
    let sub = |x: &Value| format_value(atoms, x, depth + 1, max_depth);
    match v {
        Value::Null => "null".into(),
        Value::Undefined => "undefined".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int32(i) => i.to_string(),
        Value::Float64(d) => {
            let s = if *d == 0.0 && d.is_sign_negative() { "-0".into() } else { js_number(*d) };
            if d.is_finite() && !s.contains(['.', 'e']) {
                s + ".0"
            } else {
                s
            }
        }
        Value::String(s) => quote_listing(s),
        Value::Object(props) => {
            let items: Vec<String> =
                props.iter().map(|(k, x)| format!("{}: {}", atom_text(atoms, *k), sub(x))).collect();
            format!("{{ {} }}", items.join(", "))
        }
        Value::Array(items) | Value::Template { items, .. } => {
            let items: Vec<String> = items.iter().map(sub).collect();
            format!("[ {} ]", items.join(", "))
        }
        Value::BigNum { kind, digits } => {
            let suffix = match kind {
                BigKind::Int => "n",
                BigKind::Float => "l",
                BigKind::Decimal => "m",
            };
            format!("{digits}{suffix}")
        }
        Value::Function(f) => format!("_function_{}", f.index),
        Value::Module(_) => "_module".into(),
        Value::TypedArray { .. } => "_typed_array".into(),
        Value::ArrayBuffer(b) => format!("_ArrayBuffer_{}", b.len()),
        Value::SharedArrayBuffer(b) => format!("_SharedArrayBuffer_{}", b.len()),
        Value::Date(x) => format!("new Date({})", sub(x)),
        Value::ObjectValue(x) => format!("Object({})", sub(x)),
        Value::ObjectReference(i) => format!("_obj_ref_{i}"),
    }
}

/// Constant pool numbering: the listing numbers every constant of the
/// program with one running counter, in the order functions are listed.
struct CpoolCounter(usize);

/// Text of the operands of an instruction (without the leading space).
fn operand_text(atoms: &AtomTable, info: &OpInfo, bc: &[u8], pc: usize, base: usize, be: bool) -> String {
    let p = &bc[pc + 1..];
    let target = || match label_target(info, bc, pc, be) {
        Some(t) if t >= 0 && t as usize <= bc.len() => format!("-> 0x{t:04X}"),
        _ => "-> <invalid>".into(),
    };
    match info.fmt {
        Fmt::none | Fmt::none_int | Fmt::none_loc | Fmt::none_arg | Fmt::none_var_ref | Fmt::npopx => String::new(),
        Fmt::i8 => (p[0] as i8).to_string(),
        Fmt::u8 | Fmt::loc8 => p[0].to_string(),
        Fmt::const8 => format!("c[{}]", base + p[0] as usize),
        Fmt::i16 => (rd_u16(p, be) as i16).to_string(),
        Fmt::u16 | Fmt::loc | Fmt::arg | Fmt::var_ref => rd_u16(p, be).to_string(),
        Fmt::npop_u16 => format!("{} {}", rd_u16(p, be), rd_u16(&p[2..], be)),
        Fmt::i32 => {
            let v = rd_u32(p, be);
            format!("{} (0x{:X})", v as i32, v)
        }
        Fmt::u32 => format!("0x{:X}", rd_u32(p, be)),
        Fmt::const_ => format!("c[{}]", base + rd_u32(p, be) as usize),
        Fmt::npop => format!("nargs={}", rd_u16(p, be)),
        Fmt::atom => atom_text(atoms, rd_u32(p, be)),
        Fmt::atom_u8 => format!("{} {}", atom_text(atoms, rd_u32(p, be)), p[4]),
        Fmt::atom_u16 => format!("{} {}", atom_text(atoms, rd_u32(p, be)), rd_u16(&p[4..], be)),
        Fmt::label8 | Fmt::label16 | Fmt::label | Fmt::label_u16 => target(),
        Fmt::atom_label_u8 | Fmt::atom_label_u16 => format!("{} {}", atom_text(atoms, rd_u32(p, be)), target()),
    }
}

fn operand_json(
    atoms: &AtomTable,
    info: &OpInfo,
    bc: &[u8],
    pc: usize,
    base: usize,
    be: bool,
    m: &mut Map<String, Json>,
) {
    let p = &bc[pc + 1..];
    match info.fmt {
        Fmt::i8 => {
            m.insert("operand".into(), json!(p[0] as i8));
        }
        Fmt::u8 | Fmt::loc8 => {
            m.insert("operand".into(), json!(p[0]));
        }
        Fmt::const8 => {
            m.insert("cpool_idx".into(), json!(base + p[0] as usize));
        }
        Fmt::i16 => {
            m.insert("operand".into(), json!(rd_u16(p, be) as i16));
        }
        Fmt::u16 | Fmt::loc | Fmt::arg | Fmt::var_ref => {
            m.insert("operand".into(), json!(rd_u16(p, be)));
        }
        Fmt::npop_u16 => {
            m.insert("operand".into(), json!(rd_u16(p, be)));
            m.insert("u16".into(), json!(rd_u16(&p[2..], be)));
        }
        Fmt::i32 => {
            m.insert("operand".into(), json!(rd_u32(p, be) as i32));
        }
        Fmt::u32 => {
            m.insert("operand".into(), json!(rd_u32(p, be)));
        }
        Fmt::const_ => {
            m.insert("cpool_idx".into(), json!(base + rd_u32(p, be) as usize));
        }
        Fmt::npop => {
            m.insert("nargs".into(), json!(rd_u16(p, be)));
        }
        Fmt::atom | Fmt::atom_u8 | Fmt::atom_u16 | Fmt::atom_label_u8 | Fmt::atom_label_u16 => {
            m.insert("atom".into(), json!(atoms.text(rd_u32(p, be))));
            if info.fmt == Fmt::atom_u8 {
                m.insert("u8".into(), json!(p[4]));
            } else if info.fmt == Fmt::atom_u16 {
                m.insert("u16".into(), json!(rd_u16(&p[4..], be)));
            } else if info.fmt == Fmt::atom_label_u8 {
                m.insert("u8".into(), json!(p[8]));
            } else if info.fmt == Fmt::atom_label_u16 {
                m.insert("u16".into(), json!(rd_u16(&p[8..], be)));
            }
        }
        _ => {}
    }
    if let Some(t) = label_target(info, bc, pc, be) {
        if t >= 0 && t as usize <= bc.len() {
            m.insert("target".into(), json!(t));
        } else {
            m.insert("invalid_target".into(), json!(t));
        }
    }
}

/// Text disassembler.
pub struct TextDisasm<'a> {
    prog: &'a Program,
    out: String,
    counter: CpoolCounter,
}

const IND: &str = "  ";

impl<'a> TextDisasm<'a> {
    pub fn new(prog: &'a Program) -> Self {
        TextDisasm { prog, out: String::new(), counter: CpoolCounter(0) }
    }

    pub fn finish(self) -> String {
        self.out
    }

    fn line(&mut self, s: &str) {
        self.out.push_str(IND);
        self.out.push_str(s);
        self.out.push('\n');
    }

    pub fn value(&mut self, v: &Value) {
        let atoms = &self.prog.atoms;
        match v {
            Value::Function(f) => {
                let base = self.counter.0;
                self.counter.0 += f.cpool.len();
                self.function(f, base);
            }
            Value::Module(m) => {
                self.module_header(m);
                let base = self.counter.0;
                self.counter.0 += m.func.cpool.len();
                self.function(&m.func, base);
            }
            other => {
                let s = format_value(atoms, other, 0, 8);
                let _ = writeln!(self.out, "; Top-level value: {s}");
            }
        }
    }

    fn module_header(&mut self, m: &Module) {
        let atoms = &self.prog.atoms;
        let mut s = String::new();
        let _ = writeln!(s, "; ===== Module: {} =====", atom_text(atoms, m.name));
        if !m.req_modules.is_empty() {
            s.push_str("; Imports:\n");
            for r in &m.req_modules {
                let _ = writeln!(s, ";   from \"{}\"", atom_text(atoms, *r));
            }
        }
        if !m.exports.is_empty() || !m.star_exports.is_empty() {
            s.push_str("; Exports:\n");
            for e in &m.exports {
                if e.export_type == 0 {
                    let _ = writeln!(s, ";   export {};", atom_text(atoms, e.export_name));
                } else {
                    let from = m
                        .req_modules
                        .get(e.var_idx as usize)
                        .map(|a| atom_text(atoms, *a))
                        .unwrap_or_else(|| "?".into());
                    let _ = writeln!(
                        s,
                        ";   export {{ {} as {} }} from \"{}\";",
                        atom_text(atoms, e.local_name),
                        atom_text(atoms, e.export_name),
                        from
                    );
                }
            }
        }
        for e in &m.star_exports {
            let from = m.req_modules.get(*e as usize).map_or("?".into(), |a| atom_text(atoms, *a));
            let _ = writeln!(s, ";   export * from \"{from}\";");
        }
        s.push('\n');
        self.out.push_str(&s);
    }

    fn function(&mut self, f: &Function, base: usize) {
        for v in &f.cpool {
            if let Value::Function(c) = v {
                let nb = self.counter.0;
                self.counter.0 += c.cpool.len();
                self.function(c, nb);
            }
        }
        let atoms = &self.prog.atoms;
        let fl = &f.flags;
        self.out.push('\n');
        self.line(&format!(
            "; ===== Function #{}: {} {} =====",
            f.index,
            func_kind_str(fl.func_kind),
            func_name(atoms, f)
        ));
        self.line(&format!(
            ";   args={}  vars={}  defined_args={}  stack_size={}",
            f.arg_count, f.var_count, f.defined_arg_count, f.stack_size
        ));
        self.line(&format!(
            ";   closure_vars={}  cpool={}  bytecode_len={}  locals={}",
            f.closure_vars.len(),
            f.cpool.len(),
            f.bytecode.len(),
            f.vardefs.len()
        ));
        self.line(&format!(
            ";   js_mode=0x{:02x}  func_kind={}  has_prototype={}  has_debug={}",
            f.js_mode, fl.func_kind, fl.has_prototype as u8, fl.has_debug as u8
        ));
        self.line(&format!(
            ";   need_home_object={}  is_derived_ctor={}  super_allowed={}  arguments_allowed={}",
            fl.need_home_object as u8,
            fl.is_derived_class_constructor as u8,
            fl.super_allowed as u8,
            fl.arguments_allowed as u8
        ));
        if let Some(d) = &f.debug {
            self.line(&format!(
                ";   filename={}  line={}  pc2line_len={}",
                atom_text(atoms, d.filename),
                d.line_num,
                d.pc2line.len()
            ));
        }
        if !f.vardefs.is_empty() {
            self.line(&format!("; ----- Locals / Args ({}) -----", f.vardefs.len()));
            for (i, vd) in f.vardefs.iter().enumerate() {
                self.line(&format!(
                    ";   [{:2}] {:<20} scope={} next={} kind={} {}{}{}",
                    i,
                    atom_text(atoms, vd.name),
                    vd.scope_level,
                    vd.scope_next,
                    vd.var_kind,
                    if vd.is_const { "const " } else { "" },
                    if vd.is_lexical { "lexical " } else { "" },
                    if vd.is_captured { "captured" } else { "" }
                ));
            }
        }
        if !f.closure_vars.is_empty() {
            self.line(&format!("; ----- Closure Vars ({}) -----", f.closure_vars.len()));
            for (i, cv) in f.closure_vars.iter().enumerate() {
                let kind = match cv.closure_type {
                    crate::bytecode::value::CLOSURE_GLOBAL_REF => "global_ref ",
                    crate::bytecode::value::CLOSURE_GLOBAL_DECL => "global_decl ",
                    crate::bytecode::value::CLOSURE_GLOBAL => "global ",
                    crate::bytecode::value::CLOSURE_MODULE_DECL => "module_decl ",
                    crate::bytecode::value::CLOSURE_MODULE_IMPORT => "module_import ",
                    _ => "",
                };
                self.line(&format!(
                    ";   [{:2}] {:<20} var_idx={} kind={} {}{}{}{}",
                    i,
                    atom_text(atoms, cv.name),
                    cv.var_idx,
                    cv.var_kind,
                    kind,
                    if cv.is_local { "local " } else { "" },
                    if cv.is_arg { "arg " } else { "" },
                    if cv.is_const { "const" } else { "" }
                ));
            }
        }
        if !f.cpool.is_empty() {
            self.line(&format!("; ----- Constant Pool ({} entries) -----", f.cpool.len()));
            for (i, v) in f.cpool.iter().enumerate() {
                let s = format_value(atoms, v, 0, 4);
                self.line(&format!(";   c[{}] {}", base + i, s));
            }
        }
        self.bytecode(f, base);
        self.line(&format!("; ===== End Function #{} =====", f.index));
        self.out.push('\n');
    }

    fn bytecode(&mut self, f: &Function, base: usize) {
        let atoms = &self.prog.atoms;
        let be = self.prog.big_endian;
        let bc = &f.bytecode;
        self.line(&format!("; ----- Bytecode ({} bytes) -----", bc.len()));
        if f.unreadable {
            self.line("; not readable: encrypted, or made for a modified QuickJS");
            for (k, row) in bc.chunks(16).enumerate() {
                let hex: Vec<String> = row.iter().map(|b| format!("{b:02X}")).collect();
                self.line(&format!("[0x{:04X}] {}", k * 16, hex.join(" ")));
            }
            return;
        }
        let mut pc = 0;
        while pc < bc.len() {
            let op = bc[pc];
            let info = f.dialect.info(op);
            if info.size == 0 {
                self.line(&format!("[0x{pc:04X}] <INVALID 0x{op:02X}>"));
                pc += 1;
                continue;
            }
            let sz = info.size as usize;
            if pc + sz > bc.len() {
                self.line(&format!("[0x{pc:04X}] <TRUNCATED {}>", info.name));
                break;
            }
            let mut ops = operand_text(atoms, info, bc, pc, base, be);
            // QuickJS 2026 names globals by closure variable index
            if info.fmt == Fmt::var_ref && info.name.contains("_var") && !info.name.contains("var_ref") {
                if let Some(cv) = f.closure_vars.get(rd_u16(&bc[pc + 1..], be) as usize) {
                    ops = format!("{ops} ({})", atom_text(atoms, cv.name));
                }
            }
            let sep = if ops.is_empty() { "" } else { " " };
            self.line(&format!("[0x{pc:04X}] {:<24}{sep}{ops}    ; stack -{} +{}", info.name, info.n_pop, info.n_push));
            pc += sz;
        }
    }
}

/// Assembly listing of the whole program.
pub fn disasm_text(prog: &Program) -> String {
    let mut d = TextDisasm::new(prog);
    for v in &prog.values {
        d.value(v);
    }
    d.finish()
}

fn function_json(prog: &Program, f: &Function, counter: &mut CpoolCounter, base: usize, out: &mut Vec<Json>) {
    for v in &f.cpool {
        if let Value::Function(c) = v {
            let nb = counter.0;
            counter.0 += c.cpool.len();
            function_json(prog, c, counter, nb, out);
        }
    }
    let atoms = &prog.atoms;
    let be = prog.big_endian;
    let fl = &f.flags;
    let vardefs: Vec<Json> = f
        .vardefs
        .iter()
        .enumerate()
        .map(|(i, vd)| {
            json!({
                "idx": i, "name": atoms.text(vd.name), "scope_level": vd.scope_level,
                "scope_next": vd.scope_next, "var_kind": vd.var_kind, "is_const": vd.is_const,
                "is_lexical": vd.is_lexical, "is_captured": vd.is_captured,
            })
        })
        .collect();
    let closure_vars: Vec<Json> = f
        .closure_vars
        .iter()
        .enumerate()
        .map(|(i, cv)| {
            json!({
                "idx": i, "name": atoms.text(cv.name), "var_idx": cv.var_idx, "var_kind": cv.var_kind,
                "closure_type": cv.closure_type, "is_local": cv.is_local, "is_arg": cv.is_arg, "is_const": cv.is_const, "is_lexical": cv.is_lexical,
            })
        })
        .collect();
    let cpool: Vec<Json> = f
        .cpool
        .iter()
        .enumerate()
        .map(|(i, v)| json!({"idx": base + i, "value": format_value(atoms, v, 0, 4)}))
        .collect();
    let mut insns = Vec::new();
    let bc = &f.bytecode;
    let mut pc = 0;
    while pc < bc.len() {
        let op = bc[pc];
        let info = f.dialect.info(op);
        if info.size == 0 {
            insns.push(json!({"pc": pc, "op": "<invalid>", "opcode": op}));
            pc += 1;
            continue;
        }
        let sz = info.size as usize;
        if pc + sz > bc.len() {
            insns.push(json!({"pc": pc, "op": "<truncated>", "name": info.name}));
            break;
        }
        let mut m = Map::new();
        m.insert("pc".into(), json!(pc));
        m.insert("op".into(), json!(info.name));
        m.insert("size".into(), json!(sz));
        m.insert("pop".into(), json!(info.n_pop));
        m.insert("push".into(), json!(info.n_push));
        operand_json(atoms, info, bc, pc, base, be, &mut m);
        insns.push(Json::Object(m));
        pc += sz;
    }
    let mut j = json!({
        "index": f.index,
        "name": if f.name == 0 { String::new() } else { atoms.text(f.name) },
        "kind": func_kind_str(fl.func_kind),
        "dialect": f.dialect.name(),
        "arg_count": f.arg_count,
        "var_count": f.var_count,
        "defined_arg_count": f.defined_arg_count,
        "stack_size": f.stack_size,
        "js_mode": f.js_mode,
        "flags": {
            "has_prototype": fl.has_prototype, "has_simple_parameter_list": fl.has_simple_parameter_list,
            "is_derived_class_constructor": fl.is_derived_class_constructor, "need_home_object": fl.need_home_object,
            "func_kind": fl.func_kind, "new_target_allowed": fl.new_target_allowed,
            "super_call_allowed": fl.super_call_allowed, "super_allowed": fl.super_allowed,
            "arguments_allowed": fl.arguments_allowed, "has_debug": fl.has_debug,
        },
        "vardefs": vardefs,
        "closure_vars": closure_vars,
        "cpool": cpool,
        "bytecode_len": bc.len(),
        "bytecode": insns,
    });
    if let Some(d) = &f.debug {
        j["debug"] = json!({"filename": atoms.text(d.filename), "line": d.line_num, "pc2line_len": d.pc2line.len()});
    }
    out.push(j);
}

/// Structured dump of the whole program as JSON.
pub fn disasm_json(prog: &Program, file: &str, file_size: usize, payload_size: usize) -> Json {
    let atoms = &prog.atoms;
    let mut counter = CpoolCounter(0);
    let mut blobs = Vec::new();
    for v in &prog.values {
        let mut functions = Vec::new();
        let mut blob = Map::new();
        match v {
            Value::Function(f) => {
                blob.insert("type".into(), json!("script"));
                let base = counter.0;
                counter.0 += f.cpool.len();
                function_json(prog, f, &mut counter, base, &mut functions);
            }
            Value::Module(m) => {
                blob.insert("type".into(), json!("module"));
                blob.insert("name".into(), json!(atoms.text(m.name)));
                blob.insert("requires".into(), json!(m.req_modules.iter().map(|a| atoms.text(*a)).collect::<Vec<_>>()));
                let exports: Vec<Json> = m
                    .exports
                    .iter()
                    .map(|e| {
                        if e.export_type == 0 {
                            json!({"type": "local", "var_idx": e.var_idx, "name": atoms.text(e.export_name)})
                        } else {
                            json!({"type": "indirect", "module_idx": e.var_idx,
                                   "local_name": atoms.text(e.local_name), "name": atoms.text(e.export_name)})
                        }
                    })
                    .collect();
                blob.insert("exports".into(), json!(exports));
                blob.insert("star_exports".into(), json!(m.star_exports));
                let imports: Vec<Json> = m
                    .imports
                    .iter()
                    .map(|i| json!({"var_idx": i.var_idx, "name": atoms.text(i.import_name), "module_idx": i.req_module_idx}))
                    .collect();
                blob.insert("imports".into(), json!(imports));
                blob.insert("has_tla".into(), json!(m.has_tla));
                let base = counter.0;
                counter.0 += m.func.cpool.len();
                function_json(prog, &m.func, &mut counter, base, &mut functions);
            }
            other => {
                blob.insert("type".into(), json!("value"));
                blob.insert("value".into(), json!(format_value(atoms, other, 0, 8)));
            }
        }
        blob.insert("functions".into(), json!(functions));
        blobs.push(Json::Object(blob));
    }
    json!({
        "file": file,
        "size": file_size,
        "bytecode_size": payload_size,
        "version": prog.version,
        "big_endian": prog.big_endian,
        "atom_count": atoms.user.len(),
        "first_atom": atoms.first_atom,
        "atom_flavour": atoms.flavor.name(),
        "blobs": blobs,
    })
}

/// Classic hex dump of a byte buffer.
pub fn hex_dump(buf: &[u8]) -> String {
    let mut out = format!("; ===== Hex dump ({} bytes) =====\n", buf.len());
    for (row, chunk) in buf.chunks(16).enumerate() {
        let _ = write!(out, "{:08x}  ", row * 16);
        for j in 0..16 {
            match chunk.get(j) {
                Some(b) => {
                    let _ = write!(out, "{b:02x} ");
                }
                None => out.push_str("   "),
            }
            if j == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &c in chunk {
            out.push(if (0x20..0x7f).contains(&c) { c as char } else { '.' });
        }
        out.push_str("|\n");
    }
    out
}

/// The atom table listing (`--atoms`).
pub fn atom_listing(prog: &Program) -> String {
    let a = &prog.atoms;
    let mut out = format!(
        "; ===== Atom Table ({} atoms, first_atom={}, flavour={}) =====\n",
        a.user.len(),
        a.first_atom,
        a.flavor.name()
    );
    for (i, s) in a.user.iter().enumerate() {
        let _ = writeln!(
            out,
            ";   [{}] {}{}",
            a.first_atom as usize + i,
            if s.wide { "(wide) " } else { "" },
            quote_listing(s)
        );
    }
    out.push('\n');
    out
}

/// Statistics (`--stats`).
pub fn stats(prog: &Program) -> String {
    let funcs = prog.functions();
    let cpool: usize = funcs.iter().map(|f| f.cpool.len()).sum();
    let bytes: usize = funcs.iter().map(|f| f.bytecode.len()).sum();
    let dialect = funcs.iter().map(|f| f.dialect).find(|d| d.is_frida()).or(funcs.first().map(|f| f.dialect));
    let a = &prog.atoms;
    let mut out = String::from("; ===== Statistics =====\n");
    let _ = writeln!(out, ";   atoms:        {}", a.user.len());
    let _ = writeln!(out, ";   first_atom:   {}", a.first_atom);
    let _ = writeln!(out, ";   atom flavour: {}", a.flavor.name());
    let _ = writeln!(out, ";   opcodes:      {}", dialect.map_or("vanilla", |d| d.name()));
    let _ = writeln!(out, ";   obj_refs:     {}", prog.obj_refs);
    let _ = writeln!(out, ";   big_endian:   {}", if prog.big_endian { "yes" } else { "no" });
    let _ = writeln!(out, ";   modules:      {}", prog.values.len());
    let _ = writeln!(out, ";   functions:    {}", funcs.len());
    let _ = writeln!(out, ";   cpool:        {cpool}");
    let _ = writeln!(out, ";   bytecode:     {bytes} bytes");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::Flavor;

    #[test]
    fn every_item_has_one_line() {
        let user = vec![JsString::from_str("a\nb\u{1b}[2J\u{85}é")];
        let atoms = AtomTable { user, first_atom: 10, flavor: Flavor::Vanilla };
        assert_eq!(atom_text(&atoms, 10), "a\\nb\\x1b[2J\\x85é");
        assert_eq!(quote_listing(&atoms.user[0]), "\"a\\nb\\x1b[2J\\x85é\"");
        assert_eq!(format_value(&atoms, &Value::Float64(-0.0), 0, 1), "-0.0");
    }
}
