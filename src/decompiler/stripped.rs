//! Functions compiled without debug information.
//!
//! They keep the number of their variables, but not the table that names
//! them.  A new table is made here, for the decompiler only.  The names of
//! ordinary variables are gone; those that QuickJS itself gives (`this`,
//! `new.target`, private names, ...) follow from the instructions that
//! initialise them.

use std::collections::HashSet;

use crate::bytecode::insn::{Code, Insn};
use crate::bytecode::opcodes::Op;
use crate::bytecode::value::{AtomTable, Function, Program, Value, VarDef};

// JSVarKindEnum
const FUNCTION_NAME: u8 = 4;
const PRIVATE_FIELD: u8 = 5;
const PRIVATE_METHOD: u8 = 6;

/// Give every function that has none a table of variables.
pub fn restore_stripped_slots(prog: &mut Program) {
    let (atoms, be) = (&prog.atoms, prog.big_endian);
    // a file bounds what it can ask for; code read from memory has no size
    let mut budget = if prog.size == 0 { 1 << 18 } else { prog.size.min(1 << 18) };
    for v in &mut prog.values {
        match v {
            Value::Module(m) => restore(&mut m.func, atoms, be, &mut budget),
            Value::Function(f) => {
                restore(f, atoms, be, &mut budget);
                name_result(f, atoms, be);
            }
            _ => {}
        }
    }
}

fn restore(f: &mut Function, atoms: &AtomTable, be: bool, budget: &mut usize) {
    let count = usize::from(f.arg_count) + usize::from(f.var_count);
    if f.vardefs.is_empty() && count <= *budget && count <= 4096 {
        *budget -= count;
        let unknown = VarDef {
            name: 0,
            scope_level: 0,
            scope_next: -1,
            var_kind: 0,
            is_const: false,
            is_lexical: false,
            is_captured: false,
        };
        f.vardefs.resize(count, unknown);
    }
    // (QuickJS 2026 keeps the table, without the names)
    if !f.unreadable && !f.vardefs.is_empty() && !f.flags.has_debug && f.vardefs.iter().all(|v| v.name == 0) {
        let code = Code::of(f, be);
        name_prologue(f, &code.insns, atoms);
        name_class_parts(f, &code.insns, atoms);
        // the dead zone of `let` and `const` starts with this instruction
        for ins in code.insns.iter().filter(|i| i.op == Op::SetLocUninitialized) {
            if let Some(v) = local(f, ins) {
                v.is_lexical = true;
                v.scope_level = 1;
            }
        }
    }
    for value in &mut f.cpool {
        if let Value::Function(child) = value {
            restore(child, atoms, be, budget);
            for cv in &child.closure_vars {
                if cv.is_local && cv.var_idx >= 0 {
                    let base = if cv.is_arg { 0 } else { usize::from(f.arg_count) };
                    if let Some(v) = f.vardefs.get_mut(base + cv.var_idx as usize) {
                        v.is_captured = true;
                    }
                }
            }
        }
    }
}

fn local<'a>(f: &'a mut Function, ins: &Insn) -> Option<&'a mut VarDef> {
    let slot = usize::from(f.arg_count) + usize::try_from(ins.arg).ok()?;
    f.vardefs.get_mut(slot).filter(|v| v.name == 0)
}

fn builtin(atoms: &AtomTable, name: &str) -> u32 {
    atoms.flavor.table().iter().position(|a| *a == name).unwrap_or(0) as u32
}

/// A script ends by returning the value of its last statement.
fn name_result(f: &mut Function, atoms: &AtomTable, be: bool) {
    let code = Code::of(f, be).insns;
    let ends = |i: &Insn| matches!(i.op, Op::Return | Op::ReturnAsync);
    let mut results = code.windows(2).filter(|w| ends(&w[1])).map(|w| &w[0]);
    if let Some(first) = results.next() {
        let reads = |i: &Insn| matches!(i.op, Op::GetLoc | Op::SetLoc) && i.arg == first.arg;
        if reads(first) && results.all(reads) {
            if let Some(v) = local(f, first) {
                v.name = builtin(atoms, "<ret>");
            }
        }
    }
}

/// A function starts by storing what it uses of `this`, `arguments`, ...
fn name_prologue(f: &mut Function, code: &[Insn], atoms: &AtomTable) {
    let derived = f.flags.is_derived_class_constructor;
    let mut i = 0;
    while let [value, store, ..] = &code[i..] {
        // `this` of a derived class exists once `super()` returns
        if derived && value.op == Op::SetLocUninitialized {
            if let Some(v) = local(f, value) {
                v.name = builtin(atoms, "this");
                v.is_lexical = true;
            }
            return;
        }
        if store.op != Op::PutLoc {
            return;
        }
        let own_name = f.name;
        let (name, kind) = match (value.op, value.arg) {
            (Op::PushThis, _) => (builtin(atoms, "this"), 0),
            (Op::SpecialObject, 0 | 1) => (builtin(atoms, "arguments"), 0),
            (Op::SpecialObject, 2) if derived => (builtin(atoms, "this.active_func"), 0),
            (Op::SpecialObject, 2) => (own_name, FUNCTION_NAME),
            (Op::SpecialObject, 3) => (builtin(atoms, "new.target"), 0),
            (Op::SpecialObject, 4) => (builtin(atoms, "<home_object>"), 0),
            _ => return,
        };
        if let Some(v) = local(f, store) {
            v.name = name;
            v.var_kind = if name == 0 { 0 } else { kind };
        }
        i += 2;
    }
}

/// Private names, field initialisers, and the binding of a class's name
/// inside the class.
fn name_class_parts(f: &mut Function, code: &[Insn], atoms: &AtomTable) {
    let is_store = |i: &Insn| matches!(i.op, Op::PutLoc | Op::PutLocCheckInit);
    let private = |atom: u32| atoms.text(atom).starts_with('#');
    // classes being defined: their names, and the variables that were in
    // their dead zone by then
    let mut open: Vec<(u32, HashSet<i32>)> = Vec::new();
    let mut dead: HashSet<i32> = HashSet::new();
    for (i, ins) in code.iter().enumerate() {
        let at = |k: usize| code.get(i + k);
        let (store, name, kind) = match ins.op {
            Op::SetLocUninitialized => {
                dead.insert(ins.arg);
                continue;
            }
            Op::DefineClass => {
                open.push((ins.atom, dead.clone()));
                continue;
            }
            Op::SetLoc if i > 0 && code[i - 1].op == Op::Drop => {
                // (a class without a name has no such binding)
                let Some(k) = open.iter().rposition(|(name, dead)| *name != 0 && dead.contains(&ins.arg)) else {
                    continue;
                };
                let name = open[k].0;
                open.truncate(k);
                (Some(ins), name, 0)
            }
            // a class without fields
            Op::Undefined => match at(1) {
                Some(put) if is_store(put) && open.last().is_some_and(|(_, dead)| dead.contains(&put.arg)) => {
                    (Some(put), builtin(atoms, "<class_fields_init>"), 0)
                }
                _ => continue,
            },
            Op::PrivateSymbol => (at(1).filter(|i| is_store(i)), ins.atom, PRIVATE_FIELD),
            Op::SetHomeObject => match (at(1), at(2)) {
                (Some(put), _) if is_store(put) => (Some(put), builtin(atoms, "<class_fields_init>"), 0),
                (Some(n), Some(put)) if n.op == Op::SetName && private(n.atom) && is_store(put) => {
                    (Some(put), n.atom, PRIVATE_METHOD)
                }
                _ => continue,
            },
            _ => continue,
        };
        if let Some(v) = store.and_then(|s| local(f, s)) {
            v.name = name;
            v.var_kind = kind;
            v.scope_level = 1;
            v.is_const = true;
            v.is_lexical = true;
        }
    }
}
