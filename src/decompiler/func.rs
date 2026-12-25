//! Per-function driver: nested closures, parameters, classes.

use super::ast::*;
use super::engine::*;
use super::walk::Walk;
use crate::bytecode::insn::Code;
use crate::bytecode::opcodes::{Era, Op};
use crate::bytecode::value::{Function, Program, Value};
use std::cell::Cell;
use std::collections::VecDeque;

/// Result of decompiling one function.
pub struct FuncOut {
    pub def: FuncDef,
    pub closure_names: Vec<String>,
    pub warnings: Vec<String>,
    /// See [`Eng::trouble`], and [`Eng::unlike`] for the same trouble.
    pub trouble: (usize, usize),
    /// See [`Eng::gotos`] and [`Eng::wanted`].
    pub gotos: Vec<u32>,
    pub wanted: Vec<u32>,
    /// Global declarations (scripts only).
    pub globals: Vec<(String, Option<DeclKind>)>,
    pub declared_globals: std::collections::HashSet<String>,
}

thread_local! {
    /// Functions that may still be decompiled again: each one comes with
    /// those inside it.
    static AGAIN: Cell<usize> = const { Cell::new(0) };
    /// A function around looks for an order that only reads better.
    static LOOKING: Cell<bool> = const { Cell::new(false) };
}
const MAX_AGAIN: usize = 20_000;

/// Allow [`MAX_AGAIN`] more attempts, for a new script.
pub fn allow_attempts() {
    AGAIN.with(|a| a.set(MAX_AGAIN));
}

/// Functions with more instructions get no labeled blocks.
const MAX_BLOCK_CODE: usize = 20_000;

/// Decompile `f`.  When its code does not have the order of a compiler, other
/// orders are tried, for one that gives statements only.  The jumps that are
/// left become `break`s out of labeled blocks, where these can be placed.
pub fn decompile_function(prog: &Program, f: &Function, parent: Option<&Env>, role: Role, depth: usize) -> FuncOut {
    let be = prog.big_endian;
    let first = Code::of(f, be);
    let mut best = attempt(prog, f, &first, &[], parent, role, depth);
    if best.trouble == (0, 0) || f.unreadable {
        return best;
    }
    let may_go_on = || AGAIN.with(|a| a.get()) > 0;
    let script = matches!(role, Role::Script | Role::Module);
    if best.trouble.0 == 0 {
        // it is right: each order once, without those of the functions inside
        // (they would multiply)
        if LOOKING.with(|l| l.get()) {
            return best;
        }
        let better = |code: &Code| {
            LOOKING.with(|l| l.set(true));
            let new = attempt(prog, f, code, &[], parent, role, depth);
            LOOKING.with(|l| l.set(false));
            new.trouble == (0, 0)
        };
        let code = super::flow::other_orders(f, be, script).take_while(|_| may_go_on()).find(better);
        return code.map_or(best, |code| attempt(prog, f, &code, &[], parent, role, depth));
    }
    let with_blocks = |mut best: FuncOut, code: &Code| {
        // (a block may show where the next one is needed, also when the
        // result is only as good)
        let mut blocks: Vec<u32> = Vec::new();
        let mut targets = [best.gotos.clone(), best.wanted.clone()];
        for _ in 0..3 {
            let mut tried = blocks.clone();
            let mut next = None;
            // (a form that was given up may want a block that is in the way)
            for more in &targets {
                let mut all = blocks.clone();
                for &t in more {
                    if !all.contains(&t) {
                        all.push(t);
                    }
                }
                if all == tried {
                    continue;
                }
                if best.trouble == (0, 0) || code.insns.len() > MAX_BLOCK_CODE || !may_go_on() {
                    return best;
                }
                tried.clone_from(&all);
                let new = attempt(prog, f, code, &all, parent, role, depth);
                if new.trouble < best.trouble || next.is_none() && new.trouble == best.trouble {
                    next = Some((all, [new.gotos.clone(), new.wanted.clone()]));
                }
                if new.trouble < best.trouble {
                    best = new;
                }
            }
            let Some(next) = next else { break };
            (blocks, targets) = next;
        }
        best
    };
    // (what was not obfuscated may be worse after the clean-up; what is in
    // order now is better with labeled blocks than scrambled)
    let original = || f.clean.iter().map(|_| Code::original(f, be));
    let mut other: Option<(FuncOut, Code)> = None;
    for code in super::flow::other_orders(f, be, script).chain(original().filter(|_| !first.ordered)) {
        if !may_go_on() {
            break;
        }
        let new = attempt(prog, f, &code, &[], parent, role, depth);
        if new.trouble < other.as_ref().map_or(best.trouble, |o| o.0.trouble) {
            let done = new.trouble == (0, 0);
            other = Some((new, code));
            if done {
                break;
            }
        }
    }
    let other = other.map(|(new, code)| with_blocks(new, &code));
    if let Some(new) = other {
        if new.trouble == (0, 0) {
            return new;
        }
        best = with_blocks(best, &first);
        if new.trouble < best.trouble {
            best = new;
        }
    } else {
        best = with_blocks(best, &first);
    }
    if !first.ordered || best.trouble == (0, 0) || !may_go_on() {
        return best;
    }
    // (one that does not work out leaves the others)
    if first.insns.len() <= MAX_BLOCK_CODE {
        let mut some = None;
        super::flow::order_some(prog, f, script, |code| {
            if !may_go_on() {
                return false;
            }
            let new = with_blocks(attempt(prog, f, code, &[], parent, role, depth), code);
            let good = new.trouble == (0, 0);
            if good {
                some = Some(new);
            }
            good
        });
        if let Some(new) = some {
            return new;
        }
    }
    for code in original() {
        let new = with_blocks(attempt(prog, f, &code, &[], parent, role, depth), &code);
        if new.trouble < best.trouble {
            best = new;
        }
    }
    best
}

/// `blocks`: where labeled blocks may end.
fn attempt(
    prog: &Program,
    f: &Function,
    code: &Code,
    blocks: &[u32],
    parent: Option<&Env>,
    role: Role,
    depth: usize,
) -> FuncOut {
    AGAIN.with(|a| a.set(a.get().saturating_sub(1)));
    let mut eng = Eng::new(prog, f, code.clone(), parent, role);
    eng.blocks = blocks.to_vec();
    eng.nest = depth;
    let n = eng.code.insns.len();
    let mut body = Vec::new();
    if depth > 200 {
        body.push(Stmt::Comment("function nested too deeply".into()));
    } else if f.unreadable {
        body.push(Stmt::Comment(format!("{} bytes of code, not readable: encrypted or renumbered", f.bytecode.len())));
        // the functions in it may be readable
        for (k, v) in f.cpool.iter().enumerate() {
            if matches!(v, Value::Function(_)) {
                eng.pool_uses[k] += 1;
                let e = eng.closure_expr(k, Role::Nested);
                body.push(Stmt::Expr(e));
            }
        }
    } else {
        let _ = eng.region(0, n, Vec::new(), &mut body);
        let lost = eng.left_out(&body);
        if lost > 0 {
            eng.trouble += lost;
            eng.warn("part of the code is missing in the output");
        }
        // what stands for a value of the interpreter is no JavaScript
        let mut unknown = 0;
        super::passes::visit_stmts(&body, &mut |e| unknown += usize::from(matches!(e, Expr::Internal(_))));
        if unknown > 0 {
            eng.trouble += unknown;
            eng.warn("a value of the interpreter is used as one of the script");
        }
    }
    let mut params = eng.params();
    // (the passes would have to copy what it still holds)
    eng.closure_cache.clear();
    super::passes::function_body(&mut eng, &mut params, &mut body);
    let lexical = f.vardefs.iter().zip(&eng.env.vardef_names).filter(|(v, _)| v.is_lexical);
    let outside = super::passes::used_outside(&body, &lexical.map(|(_, name)| name).collect());
    let outside = outside.into_iter().filter(|name| !has_inside(prog, f, name)).count();
    eng.trouble += outside;
    if depth <= 200 && f.cpool.iter().enumerate().any(|(k, v)| eng.pool_uses[k] == 0 && matches!(v, Value::Function(_)))
    {
        eng.restore_declarations(&mut body);
    }
    let name = eng.own_name();
    for t in &eng.gotos {
        let name = name.as_deref().unwrap_or("<anonymous>");
        eng.warnings.push(format!("the jump to 0x{t:04x} is only a comment (in {name})"));
    }
    let style = match role {
        Role::ClassCtor { .. } => FuncStyle::ClassConstructor,
        _ => FuncStyle::Normal,
    };
    let def =
        FuncDef { name, params, body, is_async: f.is_async(), is_generator: f.is_generator(), style, called: None };
    FuncOut {
        def,
        closure_names: eng.env.closure_names,
        warnings: eng.warnings,
        trouble: (eng.trouble, eng.unlike),
        gotos: eng.gotos,
        wanted: eng.wanted,
        globals: eng.globals,
        declared_globals: eng.declared_globals,
    }
}

/// Does a function in `f` have a variable of its own with this name?
fn has_inside(prog: &Program, f: &Function, name: &str) -> bool {
    f.cpool.iter().any(|v| match v {
        Value::Function(g) => g.vardefs.iter().any(|v| prog.atoms.text(v.name) == name) || has_inside(prog, g, name),
        _ => false,
    })
}

/// The loops of `body`, without those of functions in it.
fn loops(body: &[Stmt]) -> usize {
    body.iter()
        .map(|s| match s {
            Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(.., b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _) => 1 + loops(b),
            Stmt::If(_, a, b) => loops(a) + b.as_ref().map_or(0, |b| loops(b)),
            Stmt::Labeled(_, s) => loops(std::slice::from_ref(&**s)),
            Stmt::Block(b) => loops(b),
            Stmt::Switch(_, cases) => cases.iter().map(|c| loops(&c.body)).sum(),
            Stmt::Try(b, c, f) => loops(b) + c.as_ref().map_or(0, |c| loops(&c.1)) + f.as_ref().map_or(0, |f| loops(f)),
            _ => 0,
        })
        .sum()
}

/// The ordinary `var name = function () { ... }` emitted for a prologue store.
fn declaration_name(stmt: &Stmt) -> Option<&str> {
    let Stmt::Decl(DeclKind::Var, ds) = stmt else { return None };
    let [(Pattern::Target(target), Some(Expr::Func(def)))] = ds.as_slice() else { return None };
    let Expr::Id(name) = &**target else { return None };
    (def.style == FuncStyle::Normal && def.name.is_none()).then_some(name)
}

impl<'a> Eng<'a> {
    /// How much of what the code can do is not in `body`.  The shapes the
    /// decompiler looks for are those of the compiler: in code whose order
    /// changed, what is around them could be left out without a sign.
    fn left_out(&self, body: &[Stmt]) -> usize {
        let code = &self.code.insns;
        // depth first: 1 for what leads to the current instruction, 2 for the rest
        let mut state = vec![0u8; code.len()];
        let mut heads = std::collections::HashSet::new();
        let mut todo = vec![(0, false)];
        while let Some((k, done)) = todo.pop() {
            if k >= code.len() {
                continue;
            }
            if done {
                state[k] = 2;
                continue;
            }
            match state[k] {
                1 => {
                    heads.insert(k);
                    continue;
                }
                2 => continue,
                _ => state[k] = 1,
            }
            todo.push((k, true));
            let i = &code[k];
            if i.op != Op::Goto && i.op != Op::Ret && !i.leaves() {
                todo.push((k + 1, false));
            }
            todo.extend(i.target.map(|t| (self.idx(t), false)));
        }
        let acts = |op: Op| {
            matches!(op, Op::Call | Op::CallMethod | Op::CallConstructor | Op::PutVar | Op::PutField | Op::PutArrayEl)
        };
        // (`for await` calls `next` and `return` itself)
        let own = |k: usize| {
            let mut after = code[k + 1..].iter().map(|i| i.op).filter(|op| *op != Op::Await);
            matches!(after.next(), Some(Op::IteratorGetValueDone | Op::IteratorCheckObject))
        };
        let unread = |k: usize| state[k] != 0 && !self.read[k] && acts(code[k].op) && !own(k);
        // (`[...rest]` and `yield*` are loops too)
        let hidden = |w: &[crate::bytecode::insn::Insn]| {
            w[0].op == Op::ForOfNext && w[1].op == Op::IfTrue && w[2].op == Op::DefineArrayEl
        };
        let hidden = code.windows(3).filter(|w| hidden(w)).count();
        let delegates = code.iter().any(|i| matches!(i.op, Op::YieldStar | Op::AsyncYieldStar));
        let lost = if delegates { 0 } else { heads.len().saturating_sub(loops(body) + hidden) };
        (0..code.len()).filter(|k| unread(*k)).count() + lost
    }

    /// QuickJS keeps duplicate declarations in source order in the pool,
    /// but emits a prologue store only for the last declaration of a name.
    fn restore_declarations(&mut self, body: &mut Vec<Stmt>) {
        use std::collections::HashMap;
        let mut bindings = HashMap::new();
        if self.role == Role::Nested {
            for pair in self.code.insns.chunks_exact(2) {
                if pair[0].op != Op::Fclosure || pair[1].op != Op::PutLoc {
                    break;
                }
                let Ok(local) = usize::try_from(pair[1].arg) else { continue };
                let slot = self.arg_count() + local;
                let k = pair[0].arg as usize;
                let Some(Value::Function(func)) = self.f.cpool.get(k) else { continue };
                let Some(vd) = self.f.vardefs.get(slot) else { continue };
                if vd.name != 0 && vd.name == func.name && !vd.is_lexical && vd.scope_level == 0 {
                    bindings.insert(vd.name, (k, self.env.vardef_names[slot].clone()));
                }
            }
        }
        let mut earlier: HashMap<String, Vec<usize>> = HashMap::new();
        let mut unused = Vec::new();
        for (k, value) in self.f.cpool.iter().enumerate() {
            let Value::Function(func) = value else { continue };
            if self.pool_uses[k] != 0 {
                continue;
            }
            if let Some((last, name)) = bindings.get(&func.name) {
                if k < *last {
                    earlier.entry(name.clone()).or_default().push(k);
                }
            }
            unused.push(k);
        }
        let mut restored = std::collections::HashSet::new();
        for stmt in std::mem::take(body) {
            let Some(name) = declaration_name(&stmt) else {
                body.push(stmt);
                continue;
            };
            let Some(group) = earlier.remove(name) else {
                body.push(stmt);
                continue;
            };
            let start = body.len();
            for k in group {
                let Expr::Func(mut def) = self.closure_expr(k, Role::Nested) else { continue };
                if def.style == FuncStyle::Normal && def.name.is_none() {
                    def.name = Some(name.to_owned());
                    body.push(Stmt::Func(def));
                    restored.insert(k);
                }
            }
            if body.len() == start {
                body.push(stmt);
                continue;
            }
            // Keep the winning declaration last so it is the only one
            // initialized on entry, even for calls before its source line.
            let name = name.to_owned();
            let Stmt::Decl(_, mut ds) = stmt else { unreachable!() };
            let (_, Some(Expr::Func(mut def))) = ds.remove(0) else { unreachable!() };
            def.name = Some(name);
            body.push(Stmt::Func(def));
        }
        // No evidence for a live binding: retain the source only.
        for k in unused.into_iter().filter(|k| !restored.contains(k)) {
            let text = super::printer::print_expr(&self.closure_expr(k, Role::Nested));
            body.push(Stmt::Comment(format!("Unreferenced function in constant pool [{k}]:\n{text}\n")));
        }
    }

    /// Name to print for a function expression: only when the function
    /// can refer to itself by it.
    pub(crate) fn own_name(&self) -> Option<String> {
        let has_self_binding =
            self.f.vardefs.iter().any(|vd| vd.var_kind == 4) || self.f.closure_vars.iter().any(|cv| cv.var_kind == 4);
        // up to 2020-09-06 that variable is only known by what it holds
        let early_self_binding = || {
            self.f.dialect.era() <= Era::Q2020_09
                && self.code.insns.windows(2).any(|w| {
                    w[0].op == Op::SpecialObject
                        && w[0].arg == 2
                        && matches!(w[1].op, Op::PutLoc | Op::SetLoc)
                        && self.f.name != 0
                        && self.f.vardefs.get(self.arg_count() + w[1].arg as usize).map(|vd| vd.name)
                            == Some(self.f.name)
                })
        };
        if has_self_binding || early_self_binding() {
            self.env.func_name.clone()
        } else {
            None
        }
    }

    /// Parameter list (names; defaults and patterns are recovered later).
    fn params(&self) -> Vec<Param> {
        let rest = self.code.insns.iter().find(|ins| ins.op == Op::Rest).map(|ins| ins.arg as usize);
        let mut params: Vec<Param> = (0..self.arg_count())
            .map(|i| Param {
                pat: Pattern::Target(Box::new(Expr::Id(
                    self.env.vardef_names.get(i).cloned().unwrap_or_else(|| format!("_arg{i}")),
                ))),
                default: None,
                rest: rest == Some(i) && i + 1 == self.arg_count(),
            })
            .collect();
        if let Some(i) = rest.filter(|i| *i == params.len()) {
            params.push(Param {
                pat: Pattern::Target(Box::new(Expr::Id(self.rest_name(i)))),
                default: None,
                rest: true,
            });
        }
        params
    }

    pub fn store_func(&mut self, f: Shared<FuncDef>) -> usize {
        self.funcs.push(f);
        self.funcs.len() - 1
    }

    /// `fclosure k` / `push_const k` of a function: decompile it.
    pub fn closure_expr(&mut self, k: usize, role: Role) -> Expr {
        let f: &'a Function = self.f;
        match f.cpool.get(k) {
            Some(Value::Function(b)) => self.func_expr(b, role),
            _ => Expr::Raw(format!("/* closure {k} */ undefined")),
        }
    }

    pub fn func_expr(&mut self, func: &'a Function, role: Role) -> Expr {
        if let Some(e) = self.closure_cache.get(&(func as *const Function as usize)) {
            return e.clone();
        }
        let fl = &func.flags;
        let role = if role == Role::Nested && fl.is_derived_class_constructor {
            Role::ClassCtor { derived: true }
        } else {
            role
        };
        let out = decompile_function(self.prog, func, Some(&self.env), role, self.nest + 1);
        for w in out.warnings {
            if self.warnings.len() < 50 {
                self.warnings.push(w);
            }
        }
        let mut def = out.def;
        def.called = Some(self.func_name(func.name));
        if role == Role::Nested && self.is_arrow(func) {
            def.style = FuncStyle::Arrow;
            def.name = None;
        } else if fl.need_home_object && def.style == FuncStyle::Normal {
            // uses `super`: a method, even when no class or object literal
            // around it is left (functions recovered from memory)
            def.style = FuncStyle::Method;
        }
        // (with other parameters only the class around it can make it strict)
        let simple = def.params.iter().all(|p| {
            !p.rest && p.default.is_none() && matches!(&p.pat, Pattern::Target(t) if matches!(**t, Expr::Id(_)))
        });
        if func.js_mode & !self.f.js_mode & 1 != 0 && simple {
            def.body.insert(0, use_strict());
        }
        let e = Expr::Func(Shared::new(def));
        self.closure_cache.insert(func as *const Function as usize, e.clone());
        e
    }

    fn is_arrow(&self, func: &Function) -> bool {
        let fl = &func.flags;
        if fl.has_prototype || func.flags.func_kind & 1 != 0 {
            return false;
        }
        let atoms = &self.prog.atoms;
        let local_special = func.vardefs.iter().any(|vd| {
            let n = atoms.text(vd.name);
            vd.var_kind == 4 || matches!(n.as_str(), "this" | "arguments" | "new.target" | "this.active_func")
        });
        if local_special {
            return false;
        }
        let captures_special = func.closure_vars.iter().any(|cv| {
            let n = atoms.text(cv.name);
            matches!(n.as_str(), "this" | "arguments" | "new.target")
        });
        if captures_special {
            return true;
        }
        if func.flags.func_kind == 0 {
            // normal functions without a prototype are arrows or methods
            return true;
        }
        // async: arrows inherit the parent's flags
        !fl.new_target_allowed || !fl.arguments_allowed
    }

    /// Build the class definition collected for `c`.
    pub fn build_class(&mut self, c: usize) -> ClassDef {
        let cb = ClassBuild::clone(&self.classes[c]);
        // all code of a class is strict
        let mut members = cb.members;
        for m in &mut members {
            if let ClassMemberKind::Method(_, d) = &mut m.kind {
                if d.body.first() == Some(&use_strict()) {
                    already_strict(&mut d.body);
                }
            }
        }
        let initialiser = |k: usize| {
            let mut body = self.funcs[k].body.clone();
            already_strict(&mut body);
            body
        };
        let mut fields = Vec::new();
        if let Some(k) = cb.fields_init {
            fields.extend(fields_from(&initialiser(k), false));
        }
        let mut statics = Vec::new();
        for &k in &cb.static_init {
            statics.extend(fields_from(&initialiser(k), true));
        }
        let (all, lost) = in_key_order(fields, statics, members, cb.field_keys);
        if lost > 0 {
            self.warn(&format!("{lost} computed key(s) of a class without their field"));
        }
        let ctor = cb.ctor.map(|k| self.funcs[k].clone()).and_then(|mut f| {
            f.name = None;
            f.style = FuncStyle::ClassConstructor;
            already_strict(&mut f.body);
            if is_default_ctor(&f, cb.derived) {
                None
            } else {
                Some(f)
            }
        });
        let mut class = ClassDef {
            name: cb.name.clone(),
            extends: cb.extends.clone().map(Box::new),
            constructor: ctor,
            members: all,
        };
        strict_keys(&mut class);
        for m in &mut class.members {
            // `['constructor']() {}` is a method, and `static prototype` an error
            let special =
                |n: &crate::bytecode::JsString| n.eq_str("constructor") || m.is_static && n.eq_str("prototype");
            if let PropKey::Name(n) = &m.key {
                if special(n) && !matches!(m.kind, ClassMemberKind::StaticBlock(_)) {
                    m.key = PropKey::Computed(Box::new(Expr::Str(n.clone())));
                }
            }
        }
        class
    }
}

/// The members of a class, with the fields first (instance, then static) as
/// in most code.  Keys are evaluated in the order of the members, so a field
/// with a computed one goes where that is.  The rest: keys of no field.
fn in_key_order(
    fields: Vec<ClassMember>,
    statics: Vec<ClassMember>,
    methods: Vec<ClassMember>,
    keys: Vec<FieldKey>,
) -> (Vec<ClassMember>, usize) {
    let is = |m: &ClassMember, name: &str| matches!(&m.key, PropKey::Computed(k) if matches!(&**k, Expr::Id(n) if n == name));
    let mut lists = [VecDeque::from(fields), VecDeque::from(statics)];
    let mut all = Vec::new();
    let mut lost = 0;
    let mut methods = methods.into_iter();
    let mut taken = 0;
    for key in keys {
        let place = lists.iter().position(|l| l.iter().any(|m| is(m, &key.variable)));
        let Some(list) = place.map(|l| &mut lists[l]) else {
            lost += 1;
            continue;
        };
        all.extend(methods.by_ref().take(key.before.saturating_sub(taken)));
        taken = taken.max(key.before);
        // the fields of a kind get their values in this order
        while let Some(mut m) = list.pop_front() {
            let found = is(&m, &key.variable);
            if found {
                m.key = PropKey::Computed(Box::new(key.key.clone()));
            }
            all.push(m);
            if found {
                break;
            }
        }
    }
    let [fields, statics] = lists;
    all.extend(fields.into_iter().chain(statics).chain(methods));
    (all, lost)
}

/// The directive that makes a function strict.
pub fn use_strict() -> Stmt {
    Stmt::Expr(Expr::str("use strict"))
}

/// The keys and the parent of a class are strict code too.
struct Strict;

pub fn strict_keys(class: &mut ClassDef) {
    class.extends.iter_mut().for_each(|e| Strict.expr(e));
    class.members.iter_mut().for_each(|m| Strict.key(&mut m.key));
}

impl Walk for Strict {
    fn func(&mut self, d: &mut FuncDef) {
        already_strict(&mut d.body);
    }
}

/// Leave out the directive where the code around is strict.
fn already_strict(body: &mut Vec<Stmt>) {
    if body.first() == Some(&use_strict()) {
        body.remove(0);
    }
}

/// The value of a field after the statements `before` it.
fn field_value(before: Vec<Stmt>, val: Expr, temps: &[Stmt]) -> Expr {
    let mut all = Vec::new();
    for s in &before {
        match s {
            Stmt::Expr(e) => all.push(e.clone()),
            _ => all.clear(),
        }
    }
    let used = super::passes::used_ids(&[&before[..], &[Stmt::Expr(val.clone())]].concat());
    let temps =
        temps.iter().filter(|t| super::passes::block_names(std::slice::from_ref(*t)).iter().any(|n| used.contains(n)));
    let mut body: Vec<Stmt> = temps.cloned().collect();
    if body.is_empty() && all.len() == before.len() {
        // `x = 1; a = x` -> `a = x = 1`
        let stored = matches!(all.last(), Some(Expr::Assign(op, t, _))
            if *op != "define" && matches!(&**t, Pattern::Target(t) if **t == val && matches!(val, Expr::Id(_))));
        if !stored {
            all.push(val);
        }
        return if all.len() == 1 { all.remove(0) } else { Expr::Seq(all) };
    }
    body.extend(before);
    body.push(Stmt::Return(Some(val)));
    let (is_async, is_generator, style) = (false, false, FuncStyle::Arrow);
    let f = FuncDef { name: None, params: Vec::new(), body, is_async, is_generator, style, called: None };
    Expr::Call { callee: Box::new(Expr::Func(Shared::new(f))), args: Vec::new(), optional: false }
}

/// Class fields (and static blocks) from the body of a field
/// initialiser function.
fn fields_from(body: &[Stmt], is_static: bool) -> Vec<ClassMember> {
    let mut v = Vec::new();
    let mut block: Vec<Stmt> = Vec::new();
    let mut temps: Vec<Stmt> = Vec::new();
    let flush = |block: &mut Vec<Stmt>, v: &mut Vec<ClassMember>| {
        if !block.is_empty() && is_static {
            v.push(ClassMember {
                is_static: true,
                key: PropKey::Name(crate::bytecode::JsString::default()),
                kind: ClassMemberKind::StaticBlock(std::mem::take(block)),
            });
        }
        block.clear();
    };
    for s in body {
        let field = match s {
            Stmt::Expr(Expr::Assign("define", t, val)) => match &**t {
                Pattern::Target(t) => {
                    let key = match &**t {
                        Expr::Member { name, .. } => Some(PropKey::Name(name.clone())),
                        Expr::Index { index, .. } => Some(match &**index {
                            Expr::Str(s) => PropKey::Name(s.clone()),
                            Expr::Num(n) => PropKey::Name(crate::bytecode::JsString::from_str(
                                &crate::bytecode::numfmt::js_number(*n),
                            )),
                            k => PropKey::Computed(Box::new(k.clone())),
                        }),
                        Expr::Private { name, .. } => Some(PropKey::Private(name.clone())),
                        _ => None,
                    };
                    key.map(|k| (k, (**val).clone()))
                }
                _ => None,
            },
            _ => None,
        };
        match field {
            Some((key, val)) => {
                let val = if block.is_empty() { val } else { field_value(std::mem::take(&mut block), val, &temps) };
                let init = if val == Expr::Undefined { None } else { Some(val) };
                v.push(ClassMember { is_static, key, kind: ClassMemberKind::Field(init) });
            }
            None => match s {
                Stmt::Return(None) => {}
                Stmt::Decl(_, ds) if ds.iter().all(|d| d.1.is_none()) => {
                    temps.extend(ds.iter().map(|d| Stmt::Decl(DeclKind::Let, vec![d.clone()])));
                }
                // a static block is compiled as a closure called on the class
                Stmt::Expr(Expr::Call { callee, args, .. })
                    if matches!(args.as_slice(), [Expr::This])
                        && matches!(&**callee, Expr::Member { obj, name, .. }
                            if name.eq_str("call") && matches!(&**obj, Expr::Func(f) if f.params.is_empty())) =>
                {
                    if let Expr::Member { obj, .. } = &**callee {
                        if let Expr::Func(f) = &**obj {
                            flush(&mut block, &mut v);
                            block.extend(f.body.iter().cloned());
                            flush(&mut block, &mut v);
                        }
                    }
                }
                other => block.push(other.clone()),
            },
        }
    }
    flush(&mut block, &mut v);
    v
}

fn is_default_ctor(f: &FuncDef, derived: bool) -> bool {
    if !f.params.is_empty() {
        return false;
    }
    if !derived {
        return f.body.is_empty();
    }
    match f.body.as_slice() {
        [Stmt::Expr(Expr::SuperCall(args))] => {
            matches!(args.as_slice(), [Expr::Spread(a)] if matches!(&**a, Expr::Id(n) if n == "arguments"))
        }
        _ => false,
    }
}

/// Does instruction `i` push a class constructor (`push_const` followed by
/// `define_class`)?
pub fn is_ctor_push(eng: &Eng, i: usize) -> bool {
    matches!(eng.op_at(i + 1), Some(Op::DefineClass | Op::DefineClassComputed))
}
