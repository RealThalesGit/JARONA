//! Functions compiled without debug information.
//!
//! They keep the number of their variables, but not the table that names
//! them.  A new table is made here, for the decompiler only.  The names of
//! ordinary variables are gone; those that QuickJS itself gives (`this`,
//! `new.target`, private names, ...) follow from the instructions that
//! initialise them.

use std::collections::HashSet;

use super::names::is_valid_binding;
use crate::bytecode::insn::{Code, Insn};
use crate::bytecode::opcodes::Op;
use crate::bytecode::value::{AtomTable, Function, Program, Value, VarDef};

// JSVarKindEnum
const FUNCTION_DECL: u8 = 1;
const FUNCTION_NAME: u8 = 4;
const PRIVATE_FIELD: u8 = 5;
const PRIVATE_METHOD: u8 = 6;
const PRIVATE_GETTER: u8 = 7;
const PRIVATE_SETTER: u8 = 8;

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
    if prog.functions().iter().all(|f| f.flags.has_debug) {
        return;
    }
    let atoms = &prog.atoms;
    let mut names = Names::default();
    let each = |v: &mut Value, f: &mut dyn FnMut(&mut Function)| match v {
        Value::Module(m) => f(&mut m.func),
        Value::Function(g) => f(g),
        _ => {}
    };
    for v in &mut prog.values {
        each(v, &mut |f| {
            looked_up(f, atoms, be);
        });
    }
    for v in &mut prog.values {
        each(v, &mut |f| names.collect(f, be));
    }
    for v in &mut prog.values {
        each(v, &mut |f| {
            names.give(f, atoms, be, &mut Vec::new());
        });
    }
}

/// Does `op` look a name up in the object of a `with`?
pub fn looks_up(op: Op) -> bool {
    matches!(
        op,
        Op::WithGetVar | Op::WithPutVar | Op::WithDeleteVar | Op::WithMakeRef | Op::WithGetRef | Op::WithGetRefUndef
    )
}

/// `with (o) x` looks `x` up in `o`, and then uses the variable of that name.
/// Returns the names found for the closure variables of `f`.
fn looked_up(f: &mut Function, atoms: &AtomTable, be: bool) -> Vec<(usize, u32)> {
    let args = usize::from(f.arg_count);
    let (mut own, mut outer) = (Vec::new(), Vec::new());
    let code = Code::of(f, be).insns;
    for (k, look) in code.iter().enumerate().filter(|(_, x)| looks_up(x.op) && x.arg2 == 1) {
        // (a `with` in another looks in both)
        let mut at = k + 1;
        while code.get(at + 1).is_some_and(|x| looks_up(x.op) && x.atom == look.atom) {
            at += 2;
        }
        let Some(x) = code.get(at) else { continue };
        let slot = if x.op.info().name.starts_with("make_") { x.arg2 as usize } else { x.arg.max(0) as usize };
        match x.op {
            Op::GetLoc | Op::GetLocCheck | Op::PutLoc | Op::PutLocCheck | Op::MakeLocRef => {
                own.push((args + slot, look.atom));
            }
            Op::GetArg | Op::PutArg | Op::MakeArgRef => own.push((slot, look.atom)),
            Op::GetVarRef | Op::GetVarRefCheck | Op::PutVarRef | Op::PutVarRefCheck | Op::MakeVarRefRef => {
                outer.push((slot, look.atom));
            }
            _ => {}
        }
    }
    for v in &mut f.cpool {
        let Value::Function(child) = v else { continue };
        for (n, name) in looked_up(child, atoms, be) {
            let Some(cv) = child.closure_vars.get(n) else { continue };
            let slot = cv.var_idx as usize;
            match (cv.is_local, cv.is_arg) {
                (true, true) => own.push((slot, name)),
                (true, false) => own.push((args + slot, name)),
                _ => outer.push((slot, name)),
            }
        }
    }
    if !f.flags.has_debug {
        for (slot, name) in own {
            if let Some(v) = f.vardefs.get_mut(slot).filter(|v| v.name == 0) {
                if is_valid_binding(&atoms.text(name)) {
                    v.name = name;
                }
            }
        }
    }
    outer
}

/// What a function is made for, see [`Names::stored`].
#[derive(Clone, Copy, PartialEq)]
enum Made {
    Once,
    ForBlock,
    ForVar,
}

/// Functions keep their names: a variable that holds one is called like it,
/// when no other variable could be meant.
#[derive(Default)]
struct Names {
    /// Used for something else, anywhere.
    taken: HashSet<u32>,
}

impl Names {
    /// The variables without a name that `f` stores named functions in.
    /// The compiler makes a function declared in a block twice, for the block
    /// and for the `var` of that name.
    fn stored(f: &Function, code: &[Insn]) -> Vec<(usize, u32, Made)> {
        let mut made = vec![0usize; f.cpool.len()];
        for x in code.iter().filter(|x| x.op == Op::Fclosure) {
            if let Some(times) = made.get_mut(x.arg as usize) {
                *times += 1;
            }
        }
        let mut found: Vec<(usize, u32, Made)> = Vec::new();
        let mut seen = HashSet::new();
        for (k, make) in code.iter().enumerate().filter(|(_, x)| x.op == Op::Fclosure) {
            let Some(Value::Function(child)) = f.cpool.get(make.arg as usize) else { continue };
            // (`x = function () {}` may give the name afterwards)
            let twice = made.get(make.arg as usize) == Some(&2);
            let made = match (twice, seen.insert(make.arg)) {
                (false, _) => Made::Once,
                (_, true) => Made::ForBlock,
                _ => Made::ForVar,
            };
            let (name, store) = match code.get(k + 1) {
                Some(dup) if twice && dup.op == Op::Dup => (child.name, code.get(k + 2)),
                Some(set) if set.op == Op::SetName => (set.atom, code.get(k + 2)),
                next => (child.name, next),
            };
            let Some(store) = store.filter(|x| matches!(x.op, Op::PutLoc | Op::SetLoc | Op::PutLocCheckInit)) else {
                continue;
            };
            let slot = usize::from(f.arg_count) + store.arg.max(0) as usize;
            let free =
                f.vardefs.get(slot).is_some_and(|v| v.name == 0 || twice && v.name == name) && !f.flags.has_debug;
            if free && name != 0 && !found.iter().any(|(s, ..)| *s == slot) {
                found.push((slot, name, made));
            }
        }
        found
    }

    fn collect(&mut self, f: &Function, be: bool) {
        let code = Code::of(f, be).insns;
        for ins in &code {
            if matches!(
                ins.op,
                Op::GetVar
                    | Op::GetVarUndef
                    | Op::PutVar
                    | Op::PutVarInit
                    | Op::PutVarStrict
                    | Op::DeleteVar
                    | Op::MakeVarRef
                    | Op::CheckVar
                    | Op::DefineVar
                    | Op::CheckDefineVar
                    | Op::DefineFunc
            ) {
                self.taken.insert(ins.atom);
            }
        }
        for v in &f.cpool {
            if let Value::Function(child) = v {
                self.collect(child, be);
            }
        }
    }

    /// `above`: the names of the functions around `f`.  Returns those that
    /// `f` and the functions in it ask for.
    fn give(&self, f: &mut Function, atoms: &AtomTable, be: bool, above: &mut Vec<u32>) -> HashSet<u32> {
        let code = Code::of(f, be).insns;
        let own = Names::stored(f, &code);
        let outer = above.len();
        above.extend(own.iter().map(|(_, name, _)| name));
        // (those that are known: of a function expression, or near `eval`)
        let vars = f.vardefs.iter().map(|v| v.name);
        let inner: Vec<u32> = vars.chain(f.closure_vars.iter().map(|v| v.name)).filter(|n| *n != 0).collect();
        above.extend(&inner);
        let mut below: HashSet<u32> = inner.into_iter().collect();
        for v in &mut f.cpool {
            if let Value::Function(child) = v {
                below.extend(self.give(child, atoms, be, above));
            }
        }
        above.truncate(outer);
        for &(slot, name, made) in &own {
            let text = atoms.text(name);
            let once = own.iter().filter(|(_, n, _)| *n == name).count() == 1;
            let twice = own.iter().all(|(_, n, made)| *n != name || *made != Made::Once);
            let builtin = matches!(text.as_str(), "arguments" | "eval" | "undefined" | "NaN" | "Infinity");
            let free = once && !self.taken.contains(&name) && !above.contains(&name) && !below.contains(&name);
            if (free || twice) && !builtin && is_valid_binding(&text) {
                f.vardefs[slot].name = name;
                if made == Made::ForBlock {
                    f.vardefs[slot].var_kind = FUNCTION_DECL;
                    f.vardefs[slot].is_lexical = true;
                    f.vardefs[slot].scope_level = 1;
                }
            }
        }
        below.extend(own.iter().map(|(_, name, _)| name));
        below
    }
}

fn restore(f: &mut Function, atoms: &AtomTable, be: bool, budget: &mut usize) {
    let count = usize::from(f.arg_count) + usize::from(f.var_count);
    if f.vardefs.is_empty() && count <= *budget {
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
        // (the code as it was too: the output may keep what `clean` left out)
        let original = f.clean.is_some().then(|| Code::original(f, be));
        for code in [Some(code), original].into_iter().flatten() {
            name_class_parts(f, &code.insns, atoms, be);
            // the dead zone of `let` and `const` starts with this instruction
            for ins in code.insns.iter().filter(|i| i.op == Op::SetLocUninitialized) {
                if let Some(v) = local(f, ins) {
                    v.is_lexical = true;
                    v.scope_level = 1;
                }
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
                        // (a function that calls `eval` keeps the names)
                        if v.name == 0 && is_valid_binding(&atoms.text(cv.name)) {
                            v.name = cv.name;
                            v.is_const |= cv.is_const;
                            v.is_lexical |= cv.is_lexical;
                        }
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

fn ins_before(code: &[Insn], i: usize) -> &Insn {
    &code[i.saturating_sub(1)]
}

/// The local around the class that a constructor reads the function that
/// initialises the fields from: `get_var_ref; dup; if_false`.
fn fields_slot(ctor: &Function, be: bool, depth: usize) -> Option<i32> {
    let code = Code::of(ctor, be).insns;
    let outside = |k: i32| ctor.closure_vars.get(k as usize).filter(|cv| !cv.is_arg);
    let reads = |w: &[Insn]| {
        matches!(w[0].op, Op::GetVarRef | Op::GetVarRefCheck) && w[1].op == Op::Dup && w[2].op == Op::IfFalse
    };
    if let Some(w) = code.windows(3).find(|w| reads(w)) {
        return outside(w[0].arg).map(|cv| cv.var_idx);
    }
    // (`super()` may be called by an arrow function)
    ctor.cpool.iter().filter(|_| depth < 8).find_map(|v| match v {
        Value::Function(g) => {
            let k = fields_slot(g, be, depth + 1)?;
            let through = g.closure_vars.iter().any(|cv| !cv.is_local && cv.var_idx == k);
            through.then(|| outside(k).map(|cv| cv.var_idx))?
        }
        _ => None,
    })
}

/// Private names, field initialisers, and the binding of a class's name
/// inside the class.
fn name_class_parts(f: &mut Function, code: &[Insn], atoms: &AtomTable, be: bool) {
    let fields: HashSet<i32> = code
        .iter()
        .filter(|x| x.op == Op::PushConst)
        .filter_map(|x| match f.cpool.get(x.arg as usize) {
            Some(Value::Function(ctor)) => fields_slot(ctor, be, 0),
            _ => None,
        })
        .collect();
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
            // (the name of a computed one is that of its key, and not bound)
            Op::DefineClass | Op::DefineClassComputed => {
                open.push((ins.atom, dead.clone()));
                continue;
            }
            // (`add_brand`: it has static private methods)
            Op::SetLoc if i > 0 && matches!(code[i - 1].op, Op::Drop | Op::AddBrand) => {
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
                (Some(put), _) if is_store(put) && (fields.is_empty() || fields.contains(&put.arg)) => {
                    (Some(put), builtin(atoms, "<class_fields_init>"), 0)
                }
                // a getter or a setter, whose name is lost
                (Some(put), _) if is_store(put) => {
                    let set = match f.cpool.get(ins_before(code, i).arg as usize) {
                        Some(Value::Function(g)) => g.arg_count > 0,
                        _ => false,
                    };
                    (Some(put), 0, if set { PRIVATE_SETTER } else { PRIVATE_GETTER })
                }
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
