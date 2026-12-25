//! Clean-up passes over a decompiled function body.

use std::collections::{HashMap, HashSet};

use super::ast::*;
use super::engine::*;
use super::walk::{self, Walk};
use crate::bytecode::opcodes::Era;

/// Visit every expression of a statement list (including nested
/// functions).
pub fn visit_stmts(body: &[Stmt], f: &mut dyn FnMut(&Expr)) {
    for s in body {
        visit_stmt(s, f);
    }
}

fn visit_pat(p: &Pattern, f: &mut dyn FnMut(&Expr)) {
    match p {
        Pattern::Target(e) => visit_expr(e, f),
        Pattern::Array(els, rest) => {
            for e in els.iter().flatten() {
                visit_pat(&e.pat, f);
                if let Some(d) = &e.default {
                    visit_expr(d, f);
                }
            }
            if let Some(r) = rest {
                visit_pat(r, f);
            }
        }
        Pattern::Object(props, rest) => {
            for (k, e) in props {
                if let PropKey::Computed(k) = k {
                    visit_expr(k, f);
                }
                visit_pat(&e.pat, f);
                if let Some(d) = &e.default {
                    visit_expr(d, f);
                }
            }
            if let Some(r) = rest {
                visit_pat(r, f);
            }
        }
    }
}

fn visit_func(d: &FuncDef, f: &mut dyn FnMut(&Expr)) {
    for p in &d.params {
        visit_pat(&p.pat, f);
        if let Some(x) = &p.default {
            visit_expr(x, f);
        }
    }
    visit_stmts(&d.body, f);
}

fn visit_key(k: &PropKey, f: &mut dyn FnMut(&Expr)) {
    if let PropKey::Computed(k) = k {
        visit_expr(k, f);
    }
}

pub fn visit_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Template(_, xs) | Expr::Seq(xs) | Expr::SuperCall(xs) => xs.iter().for_each(|x| visit_expr(x, f)),
        Expr::Tagged(t, _, xs) => {
            visit_expr(t, f);
            xs.iter().for_each(|x| visit_expr(x, f));
        }
        Expr::Array(xs) => xs.iter().flatten().for_each(|x| visit_expr(x, f)),
        Expr::Object(props) => {
            for p in props {
                match p {
                    Prop::KeyValue(k, v) => {
                        visit_key(k, f);
                        visit_expr(v, f);
                    }
                    Prop::Shorthand(n) => f(&Expr::Id(n.clone())),
                    Prop::Method(k, _, d) => {
                        visit_key(k, f);
                        visit_func(d, f);
                    }
                    Prop::Spread(x) | Prop::Proto(x) => visit_expr(x, f),
                }
            }
        }
        Expr::Spread(x) | Expr::Unary(_, x) | Expr::Await(x) | Expr::DynImport(x) | Expr::OptChain(x) => {
            visit_expr(x, f)
        }
        Expr::Update { arg, .. } => visit_expr(arg, f),
        Expr::Func(d) => visit_func(d, f),
        Expr::Class(c) => visit_class(c, f),
        Expr::Bin(_, a, b) | Expr::Logical(_, a, b) => {
            visit_expr(a, f);
            visit_expr(b, f);
        }
        Expr::Assign(_, p, v) => {
            visit_pat(p, f);
            visit_expr(v, f);
        }
        Expr::Cond(a, b, c) => {
            visit_expr(a, f);
            visit_expr(b, f);
            visit_expr(c, f);
        }
        Expr::Call { callee, args, .. } | Expr::New(callee, args) => {
            visit_expr(callee, f);
            args.iter().for_each(|x| visit_expr(x, f));
        }
        Expr::Member { obj, .. } | Expr::Private { obj, .. } => visit_expr(obj, f),
        Expr::Index { obj, index, .. } => {
            visit_expr(obj, f);
            visit_expr(index, f);
        }
        Expr::PrivateIn(_, x) => visit_expr(x, f),
        Expr::Yield(Some(x), _) => visit_expr(x, f),
        _ => {}
    }
}

/// Mutable walk over the subexpressions of `e` (not into functions and
/// classes).  `f` returns true when it replaced the node: its children
/// are then left alone.
pub fn visit_expr_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Expr) -> bool) {
    let each = |x: &mut Expr, f: &mut dyn FnMut(&mut Expr) -> bool| {
        if !f(x) {
            visit_expr_mut(x, f);
        }
    };
    match e {
        Expr::Template(_, xs) | Expr::Seq(xs) | Expr::SuperCall(xs) => xs.iter_mut().for_each(|x| each(x, f)),
        Expr::Tagged(t, _, xs) => {
            each(t, f);
            xs.iter_mut().for_each(|x| each(x, f));
        }
        Expr::Array(xs) => xs.iter_mut().flatten().for_each(|x| each(x, f)),
        Expr::Object(props) => {
            for p in props {
                match p {
                    Prop::KeyValue(PropKey::Computed(k), v) => {
                        each(k, f);
                        each(v, f);
                    }
                    Prop::KeyValue(_, v) | Prop::Spread(v) | Prop::Proto(v) => each(v, f),
                    _ => {}
                }
            }
        }
        Expr::Spread(x) | Expr::Unary(_, x) | Expr::Await(x) | Expr::DynImport(x) | Expr::OptChain(x) => each(x, f),
        Expr::Update { arg, .. } => each(arg, f),
        Expr::Bin(_, a, b) | Expr::Logical(_, a, b) => {
            each(a, f);
            each(b, f);
        }
        Expr::Assign(_, p, v) => {
            if let Pattern::Target(t) = &mut **p {
                if !matches!(**t, Expr::Id(_)) {
                    each(t, f);
                }
            }
            each(v, f);
        }
        Expr::Cond(a, b, c) => {
            each(a, f);
            each(b, f);
            each(c, f);
        }
        Expr::Call { callee, args, .. } | Expr::New(callee, args) => {
            each(callee, f);
            args.iter_mut().for_each(|x| each(x, f));
        }
        Expr::Member { obj, .. } | Expr::Private { obj, .. } => each(obj, f),
        Expr::Index { obj, index, .. } => {
            each(obj, f);
            each(index, f);
        }
        Expr::PrivateIn(_, x) => each(x, f),
        Expr::Yield(Some(x), _) => each(x, f),
        _ => {}
    }
}

fn visit_class(c: &ClassDef, f: &mut dyn FnMut(&Expr)) {
    if let Some(e) = &c.extends {
        visit_expr(e, f);
    }
    if let Some(k) = &c.constructor {
        visit_func(k, f);
    }
    for m in &c.members {
        visit_key(&m.key, f);
        match &m.kind {
            ClassMemberKind::Method(_, d) => visit_func(d, f),
            ClassMemberKind::Field(Some(x)) => visit_expr(x, f),
            ClassMemberKind::Field(None) => {}
            ClassMemberKind::StaticBlock(b) => visit_stmts(b, f),
        }
    }
}

fn visit_binding(b: &ForBinding, f: &mut dyn FnMut(&Expr)) {
    if b.decl.is_none() {
        // `for (x of y)` writes a variable that exists
        f(&Expr::Assign("", Box::new(b.pat.clone()), Box::new(Expr::Undefined)));
    }
    visit_pat(&b.pat, f);
}

pub fn visit_stmt(s: &Stmt, f: &mut dyn FnMut(&Expr)) {
    match s {
        Stmt::Expr(e) | Stmt::Throw(e) | Stmt::ExportDefault(e) => visit_expr(e, f),
        Stmt::Decl(_, ds) => {
            for (p, v) in ds {
                visit_pat(p, f);
                if let Some(v) = v {
                    visit_expr(v, f);
                }
            }
        }
        Stmt::Return(Some(e)) => visit_expr(e, f),
        Stmt::If(c, a, b) => {
            visit_expr(c, f);
            visit_stmts(a, f);
            if let Some(b) = b {
                visit_stmts(b, f);
            }
        }
        Stmt::While(c, b) => {
            visit_expr(c, f);
            visit_stmts(b, f);
        }
        Stmt::DoWhile(b, c) => {
            visit_stmts(b, f);
            visit_expr(c, f);
        }
        Stmt::For(init, c, u, b) => {
            match init {
                Some(ForInit::Decl(_, ds)) => {
                    for (p, v) in ds {
                        visit_pat(p, f);
                        if let Some(v) = v {
                            visit_expr(v, f);
                        }
                    }
                }
                Some(ForInit::Expr(e)) => visit_expr(e, f),
                None => {}
            }
            if let Some(c) = c {
                visit_expr(c, f);
            }
            if let Some(u) = u {
                visit_expr(u, f);
            }
            visit_stmts(b, f);
        }
        Stmt::ForIn(bd, e, b) | Stmt::ForOf(bd, e, b, _) => {
            visit_binding(bd, f);
            visit_expr(e, f);
            visit_stmts(b, f);
        }
        Stmt::Labeled(_, s) => visit_stmt(s, f),
        Stmt::Block(b) => visit_stmts(b, f),
        Stmt::Switch(d, cases) => {
            visit_expr(d, f);
            for c in cases {
                if let Some(t) = &c.test {
                    visit_expr(t, f);
                }
                visit_stmts(&c.body, f);
            }
        }
        Stmt::Try(b, c, fin) => {
            visit_stmts(b, f);
            if let Some((p, cb)) = c {
                if let Some(p) = p {
                    visit_pat(p, f);
                }
                visit_stmts(cb, f);
            }
            if let Some(fb) = fin {
                visit_stmts(fb, f);
            }
        }
        Stmt::Func(d) => visit_func(d, f),
        Stmt::Class(c) => visit_class(c, f),
        _ => {}
    }
}

/// Identifiers referenced anywhere in `body`.
pub fn used_ids(body: &[Stmt]) -> HashSet<String> {
    let mut set = HashSet::new();
    visit_stmts(body, &mut |e| {
        if let Expr::Id(n) = e {
            set.insert(n.clone());
        }
    });
    set
}

/// Names that `body` declares for itself alone.
pub(super) fn block_names(body: &[Stmt]) -> HashSet<String> {
    let mut names = HashSet::new();
    for s in body {
        match s {
            Stmt::Decl(kind, ds) if *kind != DeclKind::Var => {
                names.extend(ds.iter().flat_map(|(p, _)| super::exec::pattern_names(p)));
            }
            Stmt::Class(c) => names.extend(c.name.clone()),
            _ => {}
        }
    }
    names
}

/// Those of the variables `locals` that are used outside the block that
/// declares them (a copy of the code in another order can leave that out).
/// Functions in `body` may have variables of the same name.
pub fn used_outside<'a>(body: &[Stmt], locals: &HashSet<&'a String>) -> Vec<&'a String> {
    type Uses<'a> = HashMap<&'a String, usize>;
    fn count<'a>(body: &[Stmt], names: &HashSet<&'a String>, uses: &mut Uses<'a>) {
        visit_stmts(body, &mut |e| {
            if let Expr::Id(n) = e {
                if let Some(n) = names.get(n) {
                    *uses.entry(n).or_default() += 1;
                }
            }
        });
    }
    /// `scope`: the lists of statements that make one block.
    fn go<'a>(scope: &[&[Stmt]], left: &HashSet<&'a String>, seen: &mut Uses<'a>) {
        let names: HashSet<String> = scope.iter().flat_map(|b| block_names(b)).collect();
        let (own, left): (HashSet<_>, HashSet<_>) = left.iter().partition(|n| names.contains(n.as_str()));
        for b in scope.iter().filter(|_| !own.is_empty()) {
            count(b, &own, seen);
        }
        for s in scope.iter().flat_map(|b| b.iter()) {
            let mut s = s;
            while let Stmt::Labeled(_, x) = s {
                s = x;
            }
            match s {
                Stmt::If(_, a, b) => {
                    go(&[a], &left, seen);
                    go(&[b.as_deref().unwrap_or_default()], &left, seen);
                }
                Stmt::While(_, b)
                | Stmt::DoWhile(b, _)
                | Stmt::For(_, _, _, b)
                | Stmt::ForIn(_, _, b)
                | Stmt::ForOf(_, _, b, _)
                | Stmt::Block(b) => go(&[b], &left, seen),
                Stmt::Switch(_, cases) => go(&cases.iter().map(|c| &c.body[..]).collect::<Vec<_>>(), &left, seen),
                Stmt::Try(b, c, f) => {
                    go(&[b], &left, seen);
                    go(&[c.as_ref().map_or(&[], |c| &c.1[..])], &left, seen);
                    go(&[f.as_deref().unwrap_or_default()], &left, seen);
                }
                _ => {}
            }
        }
    }
    let (mut all, mut seen) = (Uses::new(), Uses::new());
    go(&[body], locals, &mut seen);
    count(body, &seen.keys().copied().collect(), &mut all);
    all.into_iter().filter(|(n, uses)| seen.get(n) != Some(uses)).map(|(n, _)| n).collect()
}

/// How many of the statements `next`, up to the last that uses a name
/// declared in the block `body`, must stay in that block.
pub fn bound_to_block(body: &[Stmt], next: &[Stmt]) -> usize {
    let names = block_names(body);
    let uses = |s: &Stmt| !used_ids(std::slice::from_ref(s)).is_disjoint(&names);
    next.iter().rposition(uses).map_or(0, |k| k + 1)
}

/// Mutable walk over nested statement lists.
pub fn walk_blocks_mut(body: &mut Vec<Stmt>, f: &mut dyn FnMut(&mut Vec<Stmt>)) {
    for s in body.iter_mut() {
        match s {
            Stmt::If(_, a, b) => {
                walk_blocks_mut(a, f);
                if let Some(b) = b {
                    walk_blocks_mut(b, f);
                }
            }
            Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(_, _, _, b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _)
            | Stmt::Block(b) => walk_blocks_mut(b, f),
            Stmt::Labeled(_, s) => {
                let mut v = vec![std::mem::replace(&mut **s, Stmt::Block(Vec::new()))];
                walk_blocks_mut(&mut v, f);
                // Flattening a labeled block can yield multiple statements.
                // Keep all of them under the label, even for an empty block.
                **s = if v.len() == 1 { v.pop().unwrap() } else { Stmt::Block(v) };
            }
            Stmt::Switch(_, cases) => {
                for c in cases {
                    walk_blocks_mut(&mut c.body, f);
                }
            }
            Stmt::Try(b, c, fin) => {
                walk_blocks_mut(b, f);
                if let Some((_, cb)) = c {
                    walk_blocks_mut(cb, f);
                }
                if let Some(fb) = fin {
                    walk_blocks_mut(fb, f);
                }
            }
            _ => {}
        }
    }
    f(body);
}

/// The loop `while (i < n) { ... if (c) { X; i++; } else { Y; break; } }`:
/// the update goes to the end, as `if (!c) { Y; break; } X; i++;`.
fn update_last(test: &Expr, body: &mut Vec<Stmt>) {
    let updates = |b: &[Stmt]| {
        let Some(Stmt::Expr(e)) = b.last() else { return false };
        updated_var(e).is_some_and(|n| {
            let mut seen = false;
            visit_expr(test, &mut |x| seen |= matches!(x, Expr::Id(m) if m == n));
            seen
        })
    };
    let leaves = |b: &[Stmt]| matches!(b.last(), Some(Stmt::Break(_) | Stmt::Return(_) | Stmt::Throw(_)));
    let Some(Stmt::If(_, then, Some(els))) = body.last() else { return };
    let first = updates(then) && leaves(els);
    if !first && !(updates(els) && leaves(then)) {
        return;
    }
    let names = block_names(if first { then } else { els });
    let before = &body[..body.len() - 1];
    if !names.is_disjoint(&block_names(before)) || !names.is_disjoint(&used_ids(before)) {
        return;
    }
    let Some(Stmt::If(c, then, Some(els))) = body.pop() else { unreachable!() };
    let (c, exit, rest) = if first { (negate(c), els, then) } else { (c, then, els) };
    if names.iter().any(|n| used_ids(&[Stmt::Expr(c.clone())]).contains(n) || used_ids(&exit).contains(n)) {
        // (they are other variables there)
        body.push(Stmt::If(c, exit, Some(rest)));
        return;
    }
    body.push(Stmt::If(c, exit, None));
    body.extend(rest);
}

/// In loop bodies, `if (c) { X; continue; } Y` (Y up to the end of the
/// body) becomes `if (c) { X } else { Y }`: jump threading turns the end of
/// an `if` branch inside a loop into a jump to the loop header.
fn continue_to_else(body: &mut [Stmt]) {
    for s in body.iter_mut() {
        let mut s = s;
        while let Stmt::Labeled(_, inner) = s {
            s = &mut **inner;
        }
        match s {
            Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(_, _, _, b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _) => {
                tail_else(b);
                exits_first(b);
            }
            _ => {}
        }
    }
}

/// The end of a loop body that leaves the loop:
/// `if (c) { ...continue... } break;` -> `if (!c) { break; } ... break;` and
/// `if (c) continue; X; break;` -> `if (!c) { X; break; }`.
fn exits_first(body: &mut Vec<Stmt>) {
    let leaves =
        |b: &[Stmt]| matches!(b.last(), Some(Stmt::Break(_) | Stmt::Return(_) | Stmt::Throw(_) | Stmt::Continue(_)));
    while let [.., Stmt::If(_, then, els), Stmt::Break(None)] = body.as_slice() {
        let rest = els.as_ref().unwrap_or(then);
        if !has_own_continue(rest) || (els.is_some() && has_own_continue(then)) {
            break;
        }
        let before = &body[..body.len() - 2];
        let names = block_names(rest);
        if !names.is_disjoint(&block_names(before)) || !names.is_disjoint(&used_ids(before)) {
            break;
        }
        body.pop();
        let Some(Stmt::If(c, mut then, els)) = body.pop() else { unreachable!() };
        let (c, exit, rest) = match els {
            Some(els) => {
                if !leaves(&then) {
                    then.push(Stmt::Break(None));
                }
                (c, then, els)
            }
            None => (negate(c), vec![Stmt::Break(None)], then),
        };
        body.push(Stmt::If(c, exit, None));
        body.extend(rest);
        if !leaves(body) {
            body.push(Stmt::Break(None));
        }
    }
    let skip = body.iter().rposition(|s| matches!(s, Stmt::If(_, t, None) if matches!(t[..], [Stmt::Continue(None)])));
    if let Some(k) = skip.filter(|&k| (2..=5).contains(&(body.len() - k)) && leaves(body)) {
        let rest = body.split_off(k + 1);
        if let Some(Stmt::If(c, then, _)) = body.last_mut() {
            *c = negate(std::mem::replace(c, Expr::Undefined));
            *then = rest;
        }
    }
}

fn tail_else(body: &mut Vec<Stmt>) {
    let mut k = body.len();
    while k > 0 {
        k -= 1;
        if k + 1 >= body.len() {
            continue;
        }
        let Stmt::If(_, then, None) = &body[k] else { continue };
        if then.len() < 2 || !matches!(then.last(), Some(Stmt::Continue(None))) {
            continue;
        }
        let rest = body.split_off(k + 1);
        if let Some(Stmt::If(_, then, els)) = body.last_mut() {
            then.pop();
            *els = Some(rest);
        }
    }
}

// --------------------------------------------------------------- params --

fn is_undef_test(c: &Expr, name: &str) -> bool {
    matches!(c, Expr::Bin(BinOp::StrictEq, a, u) if **u == Expr::Undefined && matches!(&**a, Expr::Id(n) if n == name))
}

/// `a === undefined ? (a = D, a) : a` -> D
fn default_of(e: &Expr, name: &str) -> Option<Expr> {
    let Expr::Cond(c, t, f) = e else { return None };
    if !is_undef_test(c, name) || !matches!(&**f, Expr::Id(n) if n == name) {
        return None;
    }
    let assign_value = |x: &Expr| -> Option<Expr> {
        match x {
            Expr::Assign("", p, v) if matches!(&**p, Pattern::Target(t) if matches!(&**t, Expr::Id(n) if n == name)) => {
                Some((**v).clone())
            }
            _ => None,
        }
    };
    // `v = 4, u = v[, u]` is the default `v = 4`
    if let Expr::Seq(xs) = &**t {
        let xs = match xs.as_slice() {
            [xs @ .., Expr::Id(n)] if n == name => xs,
            xs => xs,
        };
        if let Some(value) = xs.last().and_then(assign_value) {
            let mut all = xs[..xs.len() - 1].to_vec();
            let same =
                matches!(all.last(), Some(Expr::Assign(_, p, _)) if matches!(&**p, Pattern::Target(t) if **t == value));
            if !same {
                all.push(value);
            }
            return Some(if all.len() == 1 { all.remove(0) } else { Expr::Seq(all) });
        }
    }
    assign_value(t).or_else(|| Some((**t).clone()))
}

fn single_target(p: &Pattern) -> Option<&str> {
    match p {
        Pattern::Target(t) => match &**t {
            Expr::Id(n) => Some(n.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// `if (a === undefined) { a = D; }` -> (a, D)
fn default_statement(s: &Stmt) -> Option<(&str, Expr)> {
    let Stmt::If(c, then, None) = s else { return None };
    let [before @ .., Stmt::Expr(Expr::Assign("", p, v))] = then.as_slice() else { return None };
    let name = single_target(p)?;
    if !is_undef_test(c, name) {
        return None;
    }
    // (`a = (b = 1, D)`)
    let mut all = Vec::new();
    for s in before {
        let Stmt::Expr(e) = s else { return None };
        all.push(e.clone());
    }
    // (`a = b = 1`)
    let same = |e: &Expr| matches!(e, Expr::Assign("", p, _) if matches!(&**p, Pattern::Target(t) if t == v));
    if !all.last().is_some_and(same) {
        all.push((**v).clone());
    }
    Some((name, if all.len() == 1 { all.pop()? } else { Expr::Seq(all) }))
}

/// QuickJS up to 2020-09-06 compiled the default of a plain parameter like
/// an `if` statement.  `defined_arg_count` (the function's `length`) tells
/// it from one in the source: it stops at the first default.
/// `counted` is what `length` would be if it were for parameter `i`.
fn is_early_default(eng: &Eng, params: &[Param], i: usize, counted: usize, value: &Expr) -> bool {
    if eng.f.dialect.era() > Era::Q2020_09
        || counted < eng.f.defined_arg_count as usize
        || params[i].rest
        || params[i..].iter().any(|p| p.default.is_some())
    {
        return false;
    }
    if counted == eng.f.defined_arg_count as usize {
        return true;
    }
    // Later ones may be statements; reading those as defaults changes nothing
    // unless they use what a default cannot see: body locals, yield, await.
    let bound: Vec<String> = params.iter().flat_map(|p| super::exec::pattern_names(&p.pat)).collect();
    let locals = eng.env.vardef_names.get(params.len()..).unwrap_or(&[]);
    let mut ok = true;
    visit_expr(value, &mut |e| match e {
        Expr::Id(n) => ok &= !locals.contains(n) || bound.contains(n),
        Expr::Yield(..) | Expr::Await(..) => ok = false,
        _ => {}
    });
    ok
}

/// The copies of parameters that QuickJS keeps for default expressions.
///
/// Since 2020-11 a function with defaults first copies each parameter to a
/// lexical variable of the same name.  Only the defaults (and closures in
/// them) refer to the copies; the body uses the parameters.  Returns pairs
/// of copy and parameter names.
fn param_copies(eng: &Eng) -> Vec<(String, String)> {
    let (defs, names) = (&eng.f.vardefs, &eng.env.vardef_names);
    let args = eng.arg_count().min(defs.len());
    if eng.f.flags.has_simple_parameter_list {
        return Vec::new();
    }
    let mut copies = Vec::new();
    for (vd, copy) in defs.iter().zip(names).skip(args) {
        if vd.name == 0 || !vd.is_lexical || vd.scope_level != 1 {
            continue;
        }
        if let Some(i) = defs[..args].iter().position(|a| a.name == vd.name) {
            if names[i] != *copy {
                copies.push((copy.clone(), names[i].clone()));
            }
        }
    }
    copies
}

/// Recover default values, rest parameters and destructuring patterns
/// from the prologue of `body`.
fn recover_params(eng: &Eng, params: &mut [Param], body: &mut Vec<Stmt>) {
    let copies = param_copies(eng);
    if !copies.is_empty() {
        // Undo the copies by giving them the names of the parameters: what
        // initialises them then reads as defaults.  Unless all of them go
        // away, two variables would share a name, so keep the copies.
        let (mut new_params, mut new_body) = (params.to_vec(), body.clone());
        for (copy, arg) in &copies {
            super::rename::rename(&mut new_body, copy, arg);
        }
        prologue_params(eng, &mut new_params, &mut new_body);
        let left = new_body.iter().any(|s| match s {
            Stmt::Decl(_, ds) => ds
                .iter()
                .flat_map(|(p, _)| super::exec::pattern_names(p))
                .any(|n| copies.iter().any(|(_, arg)| *arg == n)),
            _ => false,
        });
        if !left {
            params.clone_from_slice(&new_params);
            *body = new_body;
            return;
        }
    }
    prologue_params(eng, params, body);
}

/// Does `p` assign nothing but variables listed in `names`?
fn binds_only(p: &Pattern, names: &[String]) -> bool {
    let rest_ok = |r: &Option<Box<Pattern>>| r.as_ref().map_or(true, |r| binds_only(r, names));
    match p {
        Pattern::Target(t) => matches!(&**t, Expr::Id(n) if names.contains(n)),
        Pattern::Array(els, rest) => els.iter().flatten().all(|e| binds_only(&e.pat, names)) && rest_ok(rest),
        Pattern::Object(props, rest) => props.iter().all(|(_, e)| binds_only(&e.pat, names)) && rest_ok(rest),
    }
}

/// Visit the defaults of `params` and `body`, except for its statement `skip`.
fn visit_others(params: &[Param], body: &[Stmt], skip: usize, f: &mut dyn FnMut(&Expr)) {
    params.iter().filter_map(|p| p.default.as_ref()).for_each(|d| visit_expr(d, f));
    visit_stmts(&body[..skip], f);
    visit_stmts(&body[skip + 1..], f);
}

fn mentions(params: &[Param], body: &[Stmt], skip: usize, name: &str) -> bool {
    let mut found = false;
    visit_others(params, body, skip, &mut |e| found |= matches!(e, Expr::Id(n) if n == name));
    found
}

fn is_written(params: &[Param], body: &[Stmt], skip: usize, name: &str) -> bool {
    let mut found = false;
    visit_others(params, body, skip, &mut |e| match e {
        Expr::Update { arg, .. } => found |= matches!(&**arg, Expr::Id(n) if n == name),
        Expr::Assign(_, p, _) => found |= super::exec::pattern_names(p).iter().any(|n| n == name),
        _ => {}
    });
    found
}

fn prologue_params(eng: &Eng, params: &mut [Param], body: &mut Vec<Stmt>) {
    let names: Vec<String> = params.iter().map(|p| single_target(&p.pat).unwrap_or("").to_string()).collect();
    let stripped = is_stripped(eng.f);
    // (`length` did not count the patterns, which have no name)
    let early = eng.f.dialect.era() <= Era::Q2020_09;
    // With a default anywhere, QuickJS since 2020-11 copies every parameter
    // before the body starts: the first copy of each is the parameter itself.
    let has_defaults = body.iter().any(|s| match s {
        Stmt::Decl(_, ds) => {
            ds.iter().any(|(_, v)| v.as_ref().is_some_and(|v| names.iter().any(|n| default_of(v, n).is_some())))
        }
        _ => false,
    });
    let all_copied = has_defaults && !early;
    let mut copied = vec![false; params.len()];
    let is_pattern = |i: usize| early && !stripped && names[i].starts_with("_arg");
    let counted = |i: usize| (0..i).filter(|k| !is_pattern(*k)).count();
    let k = 0;
    while k < body.len() {
        if let Some((name, value)) = default_statement(&body[k]) {
            match names.iter().position(|x| x == name) {
                Some(i) if is_early_default(eng, params, i, counted(i), &value) => {
                    let mut value = value;
                    if let Expr::Class(c) = &mut value {
                        // named after the parameter; these compilers reject
                        // a class that declares that name itself
                        if c.name.as_deref() == Some(name) {
                            c.name = None;
                        }
                    }
                    params[i].default = Some(value);
                    body.remove(k);
                    continue;
                }
                _ => break,
            }
        }
        let (target, value) = match &body[k] {
            Stmt::Decl(_, ds) if ds.len() == 1 && ds[0].1.is_some() => (ds[0].0.clone(), ds[0].1.clone().unwrap()),
            Stmt::Expr(Expr::Assign("", p, v)) => ((**p).clone(), (**v).clone()),
            _ => break,
        };
        // source is an argument, possibly with a default
        let (arg, default) = match &value {
            Expr::Id(n) if names.contains(n) => (n.clone(), None),
            e => {
                let mut found = None;
                for n in &names {
                    if let Some(d) = default_of(e, n) {
                        found = Some((n.clone(), Some(d)));
                        break;
                    }
                }
                match found {
                    Some(x) => x,
                    None => break,
                }
            }
        };
        let i = names.iter().position(|x| *x == arg).unwrap();
        // (`a = b` between two parameters)
        let bound = super::exec::pattern_names(&target);
        let others =
            params.iter().enumerate().filter(|(k, _)| *k != i).flat_map(|(_, p)| super::exec::pattern_names(&p.pat));
        if others.into_iter().any(|n| bound.contains(&n)) {
            break;
        }
        // the function's `length` ends at the first default
        if default.is_some() {
            let before = !is_pattern(i) && counted(i) < eng.f.defined_arg_count as usize;
            if before || params[i].default.is_some() {
                break;
            }
        }
        match single_target(&target) {
            Some(n) if n == arg => {
                if default.is_some() {
                    params[i].default = default;
                }
                body.remove(k);
                continue;
            }
            Some(_) if !stripped && !arg.starts_with("_arg") => break,
            _ => {}
        }
        if !stripped && !arg.starts_with("_arg") {
            break;
        }
        // a parameter binds variables of its function, not globals or properties
        if !binds_only(&target, &eng.env.vardef_names) {
            break;
        }
        // ... and its defaults cannot use a variable of the body
        let bound: Vec<String> =
            params.iter().map(|p| &p.pat).chain([&target]).flat_map(super::exec::pattern_names).collect();
        let mut outside = false;
        visit_pat(&target, &mut |e| {
            outside |= matches!(e, Expr::Id(n) if eng.env.vardef_names.contains(n) && !bound.contains(n));
        });
        if outside {
            break;
        }
        // Without names, the target may be a copy (see `param_copies`) or a
        // plain local, and the body still use the parameter.
        let copy = single_target(&target).map(str::to_string);
        if stripped && mentions(params, body, k, &arg) {
            let Some(copy) = copy else { break };
            if eng.f.flags.has_simple_parameter_list
                || ((!all_copied || copied[i])
                    && (is_written(params, body, k, &copy) || is_written(params, body, k, &arg)))
            {
                break;
            }
            // two names for one value
            copied[i] = true;
            body.remove(k);
            super::rename::rename(body, &copy, &arg);
            for p in params.iter_mut() {
                if let Some(d) = p.default.take() {
                    let mut s = [Stmt::Expr(d)];
                    super::rename::rename(&mut s, &copy, &arg);
                    let [Stmt::Expr(d)] = s else { unreachable!() };
                    p.default = Some(d);
                }
            }
            if default.is_some() {
                params[i].default = default;
            }
            continue;
        }
        params[i].pat = target;
        if default.is_some() {
            params[i].default = default;
        }
        body.remove(k);
    }
}

// ---------------------------------------------------------------- loops --

/// What closures see of the variables declared before loops.
struct Rounds {
    /// One binding for the whole loop: `for (let ...)` would renew it.
    shared: HashSet<String>,
    /// A new binding for each round, made right before the update, and the
    /// variables that the update stores, if there is one.
    renewed: HashMap<String, Option<HashSet<String>>>,
}

/// `let i = 0; while (c) { ... }`, where each round has its own `i`, is a
/// `for (let i = 0; c; ...) { ... }`.
fn renewed_loops(body: &mut Vec<Stmt>, rounds: &Rounds) {
    if rounds.renewed.is_empty() {
        return;
    }
    let mut k = 0;
    while k < body.len() {
        let first = first_renewed(body, k, rounds);
        if let Some(first) = first {
            let mut ds: Declarators = Vec::new();
            for s in body.drain(first..k) {
                if let Stmt::Decl(_, d) = s {
                    ds.extend(d);
                }
            }
            k = first;
            let (label, target) = match &mut body[k] {
                Stmt::Labeled(l, s) => (Some(l.clone()), &mut **s),
                s => (None, s),
            };
            if let Stmt::While(c, b) = target {
                let update = take_update(b, &ds, rounds, label.as_deref());
                exits_first(b);
                let c = std::mem::replace(c, Expr::Undefined);
                let test = (c != Expr::Bool(true)).then_some(c);
                *target = Stmt::For(Some(ForInit::Decl(DeclKind::Let, ds)), test, update, std::mem::take(b));
            }
        }
        k += 1;
    }
}

/// Where the declarations of the variables that the loop `body[k]` renews
/// start, if it can be written with them.
fn first_renewed(body: &[Stmt], k: usize, rounds: &Rounds) -> Option<usize> {
    let (label, inner) = match &body[k] {
        Stmt::Labeled(l, s) => (Some(l.as_str()), &**s),
        s => (None, s),
    };
    let Stmt::While(_, b) = inner else { return None };
    let later = used_ids(&body[k + 1..]);
    let renewed = |s: &Stmt| match s {
        Stmt::Decl(DeclKind::Let, ds) => ds.iter().all(|(p, _)| {
            let names = super::exec::pattern_names(p);
            !names.is_empty() && names.iter().all(|n| rounds.renewed.contains_key(n) && !later.contains(n))
        }),
        _ => false,
    };
    let first = body[..k].iter().rposition(|s| !renewed(s)).map_or(0, |i| i + 1);
    let ds: Declarators = body[first..k]
        .iter()
        .flat_map(|s| match s {
            Stmt::Decl(_, d) => d.clone(),
            _ => Vec::new(),
        })
        .collect();
    let updated = ds.iter().flat_map(|(p, _)| super::exec::pattern_names(p)).any(|n| rounds.renewed[&n].is_some());
    let ok = first < k && (!updated || take_update(&mut b.clone(), &ds, rounds, label).is_some());
    ok.then_some(first)
}

/// Take the update out of the body of a loop that renews `ds`: the same
/// statements wherever a round ends.
fn take_update(body: &mut Vec<Stmt>, ds: &Declarators, rounds: &Rounds, label: Option<&str>) -> Option<Expr> {
    let names = ds.iter().flat_map(|(p, _)| super::exec::pattern_names(p));
    let stored: HashSet<&String> = names.filter_map(|n| rounds.renewed.get(&n)?.as_ref()).flatten().collect();
    if stored.is_empty() || label.is_some_and(|l| continues_to(body, l)) {
        return None;
    }
    let mut update = None;
    if !without_update(body, true, &stored, &mut update) {
        return None;
    }
    let mut update: Vec<Expr> = update?;
    let own = block_names(body);
    if update.iter().any(|e| !used_ids(&[Stmt::Expr(e.clone())]).is_disjoint(&own)) {
        return None;
    }
    Some(if update.len() == 1 { update.remove(0) } else { Expr::Seq(update) })
}

/// In QuickJS, `continue` skips the new binding that a round of `for (let ...)`
/// ends with.  Where the program has none, the end of the round is reached
/// another way: `if (a) { if (b) continue; X } Y` -> `if (a) { if (!b) X } else Y`.
fn end_rounds(s: &mut Stmt, rounds: &Rounds, labels: &mut u32) {
    let mut label = if let Stmt::Labeled(l, _) = &*s { Some(l.clone()) } else { None };
    let target = if let Stmt::Labeled(_, x) = &mut *s { &mut **x } else { &mut *s };
    let Stmt::For(Some(ForInit::Decl(_, ds)), _, _, b) = target else { return };
    let mut names = ds.iter().flat_map(|(p, _)| super::exec::pattern_names(p));
    if !names.any(|n| rounds.renewed.contains_key(&n)) {
        return;
    }
    let end = Stmt::Continue(label.as_ref().map(|l| format!("{ROUND_END}{l}")));
    if !ends_round(b, &end) {
        return;
    }
    let mut new = b.clone();
    if !falls_to_end(&mut new, &end) {
        new = b.clone();
        let mut fresh = || {
            *labels += 1;
            format!("L{labels}")
        };
        let block = fresh();
        let to_block = Stmt::Break(Some(block.clone()));
        each_end(&mut new, &end, true, &mut |s| *s = to_block.clone());
        // (see `continue_to_cond`: a plain `break` would leave the block)
        let outer = label.clone().unwrap_or_else(fresh);
        if super::control::label_breaks(&mut new, &outer) {
            label = Some(outer);
        }
        new = vec![Stmt::Labeled(block, Box::new(Stmt::Block(new)))];
    }
    *b = new;
    let mut used = false;
    walk_blocks_mut(b, &mut |b| {
        let to = |s: &Stmt| matches!(s, Stmt::Break(l) | Stmt::Continue(l) if l.is_some() && *l == label);
        used |= b.iter().any(to);
    });
    let target = std::mem::replace(target, Stmt::Block(Vec::new()));
    *s = match label.filter(|_| used) {
        Some(l) => Stmt::Labeled(l, Box::new(target)),
        None => target,
    };
}

/// Call `f` for the statements of `body` that end the round: a `continue`
/// outside the loops in it (`own`), or `end`, the one with a label.
fn each_end(body: &mut [Stmt], end: &Stmt, own: bool, f: &mut dyn FnMut(&mut Stmt)) {
    for s in body {
        match s {
            Stmt::If(_, a, b) => {
                each_end(a, end, own, f);
                each_end(b.as_deref_mut().unwrap_or_default(), end, own, f);
            }
            Stmt::Block(b) => each_end(b, end, own, f),
            Stmt::Labeled(_, x) => each_end(std::slice::from_mut(&mut **x), end, own, f),
            Stmt::Switch(_, cases) => cases.iter_mut().for_each(|c| each_end(&mut c.body, end, own, f)),
            Stmt::Try(b, c, last) => {
                each_end(b, end, own, f);
                each_end(c.as_mut().map(|(_, b)| &mut b[..]).unwrap_or_default(), end, own, f);
                each_end(last.as_deref_mut().unwrap_or_default(), end, own, f);
            }
            Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(_, _, _, b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _) => each_end(b, end, false, f),
            s if (own && *s == Stmt::Continue(None)) || (*s == *end && *s != Stmt::Continue(None)) => f(s),
            _ => {}
        }
    }
}

fn ends_round(body: &[Stmt], end: &Stmt) -> bool {
    let mut found = false;
    each_end(&mut body.to_vec(), end, true, &mut |_| found = true);
    found
}

/// The `break`s of `body` that leave the loop it is the body of.
fn own_breaks(body: &mut [Stmt], f: &mut dyn FnMut(&mut Vec<Stmt>, usize)) {
    for s in body {
        match s {
            Stmt::If(_, a, b) => {
                breaks_in(a, f);
                if let Some(b) = b {
                    breaks_in(b, f);
                }
            }
            Stmt::Block(b) => breaks_in(b, f),
            Stmt::Labeled(_, x) => own_breaks(std::slice::from_mut(&mut **x), f),
            Stmt::Try(b, c, last) => {
                breaks_in(b, f);
                if let Some((_, b)) = c {
                    breaks_in(b, f);
                }
                if let Some(b) = last {
                    breaks_in(b, f);
                }
            }
            _ => {}
        }
    }
}

fn breaks_in(b: &mut Vec<Stmt>, f: &mut dyn FnMut(&mut Vec<Stmt>, usize)) {
    own_breaks(b, f);
    if let Some(k) = b.iter().position(|s| *s == Stmt::Break(None)) {
        f(b, k);
    }
}

fn count_breaks(b: &[Stmt]) -> usize {
    let mut n = 0;
    breaks_in(&mut b.to_vec(), &mut |_, _| n += 1);
    n
}

/// Does nothing that follows `b` run after it?
fn never_falls(b: &[Stmt]) -> bool {
    match b.last() {
        Some(Stmt::While(Expr::Bool(true), b) | Stmt::For(_, None, _, b)) => count_breaks(b) == 0,
        _ => block_terminates(b),
    }
}

/// Write `body`, at the end of a round, without what ends the round there
/// (see [`each_end`]).  False where that takes a label.
fn falls_to_end(body: &mut Vec<Stmt>, end: &Stmt) -> bool {
    let Some(k) = body.iter().position(|s| ends_round(std::slice::from_ref(s), end)) else { return true };
    let mut rest = body.split_off(k + 1);
    let clash =
        |a: &[Stmt], b: &[Stmt]| !block_names(a).is_disjoint(&used_ids(b)) || !block_names(b).is_disjoint(&used_ids(a));
    match &mut body[k] {
        Stmt::Continue(_) => {
            body.pop();
            true
        }
        Stmt::If(c, then, els) => {
            let mut other = els.take().unwrap_or_default();
            if !rest.is_empty() {
                let to = match (never_falls(then), never_falls(&other)) {
                    (true, _) => &mut other,
                    (_, true) => &mut *then,
                    _ => return false,
                };
                if clash(to, &rest) {
                    return false;
                }
                to.append(&mut rest);
            }
            if !falls_to_end(then, end) || !falls_to_end(&mut other, end) {
                return false;
            }
            if then.is_empty() && !other.is_empty() {
                *c = negate(std::mem::replace(c, Expr::Undefined));
                *then = std::mem::take(&mut other);
            }
            *els = (!other.is_empty()).then_some(other);
            true
        }
        Stmt::Block(b) => rest.is_empty() && falls_to_end(b, end),
        s @ (Stmt::While(..) | Stmt::DoWhile(..) | Stmt::For(..) | Stmt::ForIn(..) | Stmt::ForOf(..)) => {
            // `do { A; if (b) END } while (c); X` -> `while (true) { A; if (b) break; if (!c) { X } }`
            if !rest.is_empty() {
                if count_breaks(&rest) > 0 || ends_round(&rest, end) || has_own_continue(&rest) {
                    return false;
                }
                if !never_falls(&rest) {
                    rest.push(Stmt::Break(None));
                }
                match s {
                    Stmt::DoWhile(b, c) if count_breaks(b) == 0 && !has_own_continue(b) && !clash(b, &rest) => {
                        let mut b = std::mem::take(b);
                        b.push(Stmt::If(negate(c.clone()), rest, None));
                        *s = Stmt::While(Expr::Bool(true), b);
                    }
                    Stmt::While(Expr::Bool(true), b) | Stmt::For(_, None, _, b)
                        if count_breaks(b) == 1 && !clash(b, &rest) =>
                    {
                        breaks_in(b, &mut |b, k| {
                            b.truncate(k);
                            b.append(&mut rest);
                        });
                    }
                    _ => return false,
                }
            }
            let (Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(_, _, _, b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _)) = s
            else {
                return false;
            };
            own_continue_ends(b, end, &mut |s| *s = Stmt::Break(None));
            !ends_round(std::slice::from_ref(s), end)
        }
        _ => false,
    }
}

/// Those of [`each_end`] with the label, where a `break` leaves the loop
/// with the body `body`.
fn own_continue_ends(body: &mut [Stmt], end: &Stmt, f: &mut dyn FnMut(&mut Stmt)) {
    for s in body {
        match s {
            Stmt::If(_, a, b) => {
                own_continue_ends(a, end, f);
                own_continue_ends(b.as_deref_mut().unwrap_or_default(), end, f);
            }
            Stmt::Block(b) => own_continue_ends(b, end, f),
            Stmt::Try(b, c, last) => {
                own_continue_ends(b, end, f);
                own_continue_ends(c.as_mut().map(|(_, b)| &mut b[..]).unwrap_or_default(), end, f);
                own_continue_ends(last.as_deref_mut().unwrap_or_default(), end, f);
            }
            s if s == end => f(s),
            _ => {}
        }
    }
}

pub fn continues_to(body: &[Stmt], label: &str) -> bool {
    let mut found = false;
    walk_blocks_mut(&mut body.to_vec(), &mut |b| {
        found |= b.iter().any(|s| matches!(s, Stmt::Continue(Some(l)) if l.trim_start_matches(ROUND_END) == label));
    });
    found
}

/// Remove the update from the ends of the round in `body`: its own
/// `continue`s, and its end if the round ends there (`last`).
fn without_update(body: &mut Vec<Stmt>, last: bool, stored: &HashSet<&String>, update: &mut Option<Vec<Expr>>) -> bool {
    let n = body.len();
    for (i, s) in body.iter_mut().enumerate() {
        let last = last && i + 1 == n;
        let ok = match s {
            Stmt::If(_, a, b) => {
                (!last || b.is_some())
                    && without_update(a, last, stored, update)
                    && b.as_mut().map_or(true, |b| without_update(b, last, stored, update))
            }
            Stmt::Block(b) => without_update(b, last, stored, update),
            Stmt::Continue(l) if is_own(l) => i + 1 == n,
            s => !has_own_continue(std::slice::from_ref(s)),
        };
        if !ok {
            return false;
        }
    }
    let end = match body.last() {
        Some(Stmt::Continue(l)) if is_own(l) => n - 1,
        Some(Stmt::Break(_) | Stmt::Return(_) | Stmt::Throw(_) | Stmt::Continue(_)) => return true,
        Some(Stmt::If(..) | Stmt::Block(_)) if last => return true,
        _ if last => n,
        _ => return true,
    };
    let mut seen = HashSet::new();
    let start = body[..end]
        .iter()
        .rposition(|s| match s {
            Stmt::Expr(e) => !stepped_var(e).is_some_and(|v| stored.iter().any(|s| *s == v) && seen.insert(v)),
            _ => true,
        })
        .map_or(0, |i| i + 1);
    let exprs = body[start..end].iter().filter_map(|s| match s {
        Stmt::Expr(e) => Some(e.clone()),
        _ => None,
    });
    let exprs: Vec<Expr> = exprs.collect();
    if exprs.is_empty() || update.as_ref().is_some_and(|u| *u != exprs) {
        return false;
    }
    *update = Some(exprs);
    body.drain(start..end);
    true
}

/// `let i = 0; for (; c; u) {}` -> `for (let i = 0; c; u) {}`
fn form_for_loops(body: &mut Vec<Stmt>, mergeable: &HashSet<String>, rounds: &Rounds) {
    let mut k = 0;
    while k + 1 < body.len() {
        let next_is_for = match &body[k + 1] {
            Stmt::For(None, ..) => true,
            Stmt::Labeled(_, s) => matches!(**s, Stmt::For(None, ..)),
            _ => false,
        };
        let merge = match &body[k] {
            Stmt::Decl(kind, ds) if *kind != DeclKind::Var && next_is_for => {
                let names: Vec<String> = ds.iter().flat_map(|(p, _)| super::exec::pattern_names(p)).collect();
                let later = used_ids(&body[k + 2..]);
                !names.is_empty() && names.iter().all(|n| !later.contains(n) && !rounds.shared.contains(n))
            }
            _ => false,
        };
        if merge {
            let Stmt::Decl(kind, ds) = body.remove(k) else { unreachable!() };
            let target = match &mut body[k] {
                Stmt::Labeled(_, s) => &mut **s,
                s => s,
            };
            if let Stmt::For(init, _, update, _) = target {
                *init = Some(ForInit::Decl(kind, ds));
                let update: Vec<Stmt> = update.iter().cloned().map(Stmt::Expr).collect();
                // `let i = 0; for (let k = 9; ...; i++, k--)`
                let stepped = used_ids(&update);
                while k > 0 {
                    let joins = match &body[k - 1] {
                        Stmt::Decl(DeclKind::Let, ds) if kind == DeclKind::Let => match ds.as_slice() {
                            [(p, Some(_))] => single_target(p).is_some_and(|n| {
                                mergeable.contains(n) && stepped.contains(n) && !used_ids(&body[k + 1..]).contains(n)
                            }),
                            _ => false,
                        },
                        _ => false,
                    };
                    if !joins {
                        break;
                    }
                    let Stmt::Decl(_, mut first) = body.remove(k - 1) else { unreachable!() };
                    k -= 1;
                    let target = match &mut body[k] {
                        Stmt::Labeled(_, s) => &mut **s,
                        s => s,
                    };
                    if let Stmt::For(Some(ForInit::Decl(_, ds)), ..) = target {
                        first.append(ds);
                        *ds = first;
                    }
                }
            }
        }
        k += 1;
    }
}

/// Is a `continue` with this label one of the loop it stands in?
fn is_own(label: &Option<String>) -> bool {
    label.as_ref().map_or(true, |l| l == OWN_CONTINUE)
}

/// Replace the `continue`s of `body` that target the loop owning it, which
/// has the label `own`, with `by`.  Returns whether one was inside a
/// `finally` block.
pub fn own_continue_replace(body: &mut [Stmt], by: &Stmt, own: Option<&str>) -> bool {
    /// `inner`: in another loop, where only the label leads to this one.
    fn go(body: &mut [Stmt], by: &Stmt, own: Option<&str>, inner: bool, in_finally: bool) -> bool {
        let mut fin = false;
        for s in body.iter_mut() {
            match s {
                Stmt::Continue(l) if (!inner && is_own(l)) || (l.is_some() && l.as_deref() == own) => {
                    *s = by.clone();
                    fin |= in_finally;
                }
                Stmt::If(_, a, b) => {
                    fin |= go(a, by, own, inner, in_finally);
                    fin |= go(b.as_deref_mut().unwrap_or_default(), by, own, inner, in_finally);
                }
                Stmt::While(_, b)
                | Stmt::DoWhile(b, _)
                | Stmt::For(_, _, _, b)
                | Stmt::ForIn(_, _, b)
                | Stmt::ForOf(_, _, b, _) => fin |= go(b, by, own, true, in_finally),
                Stmt::Block(b) => fin |= go(b, by, own, inner, in_finally),
                Stmt::Labeled(_, x) => fin |= go(std::slice::from_mut(&mut **x), by, own, inner, in_finally),
                Stmt::Switch(_, cases) => {
                    for c in cases {
                        fin |= go(&mut c.body, by, own, inner, in_finally);
                    }
                }
                Stmt::Try(b, c, f) => {
                    fin |= go(b, by, own, inner, in_finally);
                    if let Some((_, cb)) = c {
                        fin |= go(cb, by, own, inner, in_finally);
                    }
                    fin |= go(f.as_deref_mut().unwrap_or_default(), by, own, inner, true);
                }
                _ => {}
            }
        }
        fin
    }
    go(body, by, own, false, false)
}

/// Does `body` hold a `continue` to a do-while loop's header (see
/// `HEAD_CONTINUE`): unlabeled, or labeled `own`?  With `fix`, turn them
/// into plain `continue`s.
pub fn head_continues(body: &mut [Stmt], fix: bool, own: Option<&str>) -> bool {
    let mut found = false;
    for s in body.iter_mut() {
        found |= match s {
            Stmt::Continue(Some(l))
                if l.strip_prefix(HEAD_CONTINUE).is_some_and(|r| r.is_empty() || Some(r) == own) =>
            {
                if fix {
                    let rest = l[HEAD_CONTINUE.len()..].to_string();
                    *s = Stmt::Continue((!rest.is_empty()).then_some(rest));
                }
                true
            }
            Stmt::If(_, a, b) => {
                let x = head_continues(a, fix, own);
                x | b.as_mut().is_some_and(|b| head_continues(b, fix, own))
            }
            Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(_, _, _, b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _)
            | Stmt::Block(b) => head_continues(b, fix, own),
            Stmt::Labeled(_, x) => head_continues(std::slice::from_mut(&mut **x), fix, own),
            Stmt::Switch(_, cases) => cases.iter_mut().fold(false, |f, c| f | head_continues(&mut c.body, fix, own)),
            Stmt::Try(b, c, f) => {
                let x = head_continues(b, fix, own);
                let y = c.as_mut().is_some_and(|(_, cb)| head_continues(cb, fix, own));
                x | y | f.as_mut().is_some_and(|f| head_continues(f, fix, own))
            }
            _ => false,
        };
    }
    found
}

/// Does `body` contain a `continue` that targets the loop owning it?
pub fn has_own_continue(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Continue(l) => is_own(l),
        Stmt::If(_, a, b) => has_own_continue(a) || b.as_ref().is_some_and(|b| has_own_continue(b)),
        Stmt::Block(b) => has_own_continue(b),
        Stmt::Labeled(_, s) => {
            !matches!(**s, Stmt::While(..) | Stmt::DoWhile(..) | Stmt::For(..) | Stmt::ForIn(..) | Stmt::ForOf(..))
                && has_own_continue(std::slice::from_ref(&**s))
        }
        Stmt::Switch(_, cases) => cases.iter().any(|c| has_own_continue(&c.body)),
        Stmt::Try(b, c, f) => {
            has_own_continue(b)
                || c.as_ref().is_some_and(|(_, cb)| has_own_continue(cb))
                || f.as_ref().is_some_and(|f| has_own_continue(f))
        }
        _ => false,
    })
}

/// Variable that a loop's update expression steps or replaces.
pub fn stepped_var(e: &Expr) -> Option<&str> {
    match e {
        Expr::Assign("", p, _) => single_target(p),
        e => updated_var(e),
    }
}

/// Variable updated by a loop-update style expression.
fn updated_var(e: &Expr) -> Option<&str> {
    match e {
        Expr::Update { arg, .. } => match &**arg {
            Expr::Id(n) => Some(n),
            _ => None,
        },
        Expr::Assign(op, p, _) if !op.is_empty() => single_target(p),
        _ => None,
    }
}

/// `while (c) { ...; i++ }` -> `for (; c; i++) { ... }`, absorbing the
/// declaration of `i` right before the loop when that cannot change the
/// meaning of closures (`for (let ...)` has one binding per iteration).
fn while_to_for(body: &mut Vec<Stmt>, mergeable: &HashSet<String>) {
    let mut k = 0;
    while k < body.len() {
        if let Stmt::While(c, b) = &mut body[k] {
            update_last(c, b);
        }
        let convert = match &body[k] {
            Stmt::While(_, b) if bound_to_block(b, &b[b.len().saturating_sub(1)..]) > 0 => false,
            Stmt::While(c, b) if b.len() >= 2 && !has_own_continue(b) => match b.last() {
                Some(Stmt::Expr(e)) => updated_var(e).is_some_and(|n| {
                    let mut seen = false;
                    visit_expr(c, &mut |x| seen |= matches!(x, Expr::Id(m) if m == n));
                    seen
                }),
                _ => false,
            },
            _ => false,
        };
        if convert {
            let Stmt::While(c, mut b) = std::mem::replace(&mut body[k], Stmt::Block(Vec::new())) else {
                unreachable!()
            };
            let Some(Stmt::Expr(u)) = b.pop() else { unreachable!() };
            let var = updated_var(&u).unwrap_or("").to_string();
            let mut init = None;
            if k > 0 {
                if let Stmt::Decl(kind, ds) = &body[k - 1] {
                    let names: Vec<String> = ds.iter().flat_map(|(p, _)| super::exec::pattern_names(p)).collect();
                    let later = used_ids(&body[k + 1..]);
                    let ok = names.contains(&var)
                        && match kind {
                            DeclKind::Var => true,
                            _ => names.iter().all(|n| mergeable.contains(n) && !later.contains(n)),
                        };
                    if ok {
                        init = Some(ForInit::Decl(*kind, ds.clone()));
                    }
                }
            }
            if init.is_some() {
                body.remove(k - 1);
                k -= 1;
            }
            body[k] = Stmt::For(init, Some(c), Some(u), b);
        }
        k += 1;
    }
}

/// `i = 0; for (; i < n; i++) {}` -> `for (i = 0; i < n; i++) {}`, also
/// with `var`: neither has a scope of its own, so nothing else changes.
fn absorb_inits(body: &mut Vec<Stmt>) {
    /// The most statements to move: more make the loop head hard to read.
    const MAX_INITS: usize = 3;
    // valid between the parentheses of `for`: `in` hidden in one of these
    // would be read as `for (x in y)`
    let plain = |v: &Expr| {
        let mut ok = true;
        visit_expr(v, &mut |e| ok &= !matches!(e, Expr::Func(_) | Expr::Class(_) | Expr::Yield(..)));
        ok
    };
    let mut k = 1;
    while k < body.len() {
        let mut target = &body[k];
        while let Stmt::Labeled(_, s) = target {
            target = s;
        }
        let Stmt::For(None, test, update, _) = target else {
            k += 1;
            continue;
        };
        let mut tested = HashSet::new();
        if let Some(c) = test {
            visit_expr(c, &mut |e| {
                if let Expr::Id(n) = e {
                    tested.insert(n.clone());
                }
            });
        }
        let updates = match update {
            Some(Expr::Seq(xs)) => xs.as_slice(),
            Some(u) => std::slice::from_ref(u),
            None => &[],
        };
        let stepped: HashSet<String> = updates.iter().filter_map(stepped_var).map(str::to_string).collect();
        // the statements before the loop that set its variables, all of one
        // kind (`var` or plain assignments)
        let mut first = k;
        let mut counts = false;
        while first > 0 && k - first < MAX_INITS {
            let sets: Vec<(&str, &Expr)> = match &body[first - 1] {
                Stmt::Expr(Expr::Assign("", p, v)) => single_target(p).map(|n| (n, &**v)).into_iter().collect(),
                Stmt::Decl(DeclKind::Var, ds) => {
                    let all: Vec<_> = ds.iter().filter_map(|(p, v)| Some((single_target(p)?, v.as_ref()?))).collect();
                    if all.len() == ds.len() {
                        all
                    } else {
                        Vec::new()
                    }
                }
                _ => break,
            };
            let ours = |n: &str| stepped.contains(n) || tested.contains(n);
            let same_kind =
                first == k || std::mem::discriminant(&body[first - 1]) == std::mem::discriminant(&body[k - 1]);
            if sets.is_empty() || !same_kind || !sets.iter().all(|(n, v)| *n != "let" && ours(n) && plain(v)) {
                break;
            }
            counts |= sets.iter().any(|(n, _)| stepped.contains(*n) || stepped.is_empty());
            first -= 1;
        }
        if !counts {
            k += 1;
            continue;
        }
        let (mut decls, mut exprs) = (Vec::new(), Vec::new());
        for s in body.drain(first..k) {
            match s {
                Stmt::Decl(_, ds) => decls.extend(ds),
                Stmt::Expr(e) => exprs.push(e),
                _ => unreachable!(),
            }
        }
        let start = match exprs.len() {
            0 => ForInit::Decl(DeclKind::Var, decls),
            1 => ForInit::Expr(exprs.remove(0)),
            _ => ForInit::Expr(Expr::Seq(exprs)),
        };
        let mut target = &mut body[first];
        while let Stmt::Labeled(_, s) = target {
            target = s;
        }
        if let Stmt::For(init, ..) = target {
            *init = Some(start);
        }
        k = first + 1;
    }
}

// ----------------------------------------------------------- statements --

/// Expressions whose value nobody uses, as minifiers write statements:
///   `a && f();` -> `if (a) { f(); }`
///   `a ? f() : g();` -> `if (a) { f(); } else { g(); }`
///   `!f();` -> `f();`, `f(), g();` -> `f(); g();`
fn effect_statements(body: &mut Vec<Stmt>) {
    let splits = |e: &Expr| {
        matches!(
            e,
            Expr::Seq(_) | Expr::Logical(LogOp::And | LogOp::Or, ..) | Expr::Cond(..) | Expr::Unary(UnOp::Not, _)
        )
    };
    if !body.iter().any(|s| matches!(s, Stmt::Expr(e) if splits(e))) {
        return;
    }
    for s in std::mem::take(body) {
        match s {
            Stmt::Expr(e) if splits(&e) => push_effect(e, body),
            s => body.push(s),
        }
    }
}

/// Emit statements with the effects of `e`, whose value is not used.
fn push_effect(e: Expr, out: &mut Vec<Stmt>) {
    let branch = |e: Expr| {
        let mut b = Vec::new();
        push_effect(e, &mut b);
        b
    };
    let (test, then, els) = match e {
        e if e.is_literal() => return,
        Expr::Seq(xs) => return xs.into_iter().for_each(|x| push_effect(x, out)),
        Expr::Unary(UnOp::Not, x) => return push_effect(*x, out),
        Expr::Logical(LogOp::And, a, b) => (*a, branch(*b), Vec::new()),
        Expr::Logical(LogOp::Or, a, b) => (*a, Vec::new(), branch(*b)),
        Expr::Cond(c, a, b) => (*c, branch(*a), branch(*b)),
        e => return out.push(Stmt::Expr(e)),
    };
    match (then.is_empty(), els.is_empty()) {
        (true, true) => push_effect(test, out),
        (true, false) => out.push(Stmt::If(negate(test), els, None)),
        (false, _) => out.push(Stmt::If(test, then, (!els.is_empty()).then_some(els))),
    }
}

/// The value of a test that is always the same.
fn constant_test(e: &Expr) -> Option<bool> {
    match e {
        Expr::Bool(b) => Some(*b),
        Expr::Num(n) => Some(*n != 0.0 && !n.is_nan()),
        Expr::Array(v) if v.is_empty() => Some(true),
        Expr::Unary(UnOp::Not, x) => constant_test(x).map(|b| !b),
        _ => None,
    }
}

/// `if (false) { X } else { Y }` -> `Y`.  The `var`s of X belong to the
/// whole function: they are added to `vars`.  Code with functions in it
/// stays: it may be what the reader looks for.
fn drop_dead_branches(body: &mut Vec<Stmt>, vars: &mut Vec<String>) {
    let mut k = 0;
    while k < body.len() {
        let Stmt::If(c, then, els) = &mut body[k] else {
            k += 1;
            continue;
        };
        let Some(taken) = constant_test(c) else {
            k += 1;
            continue;
        };
        let els_body = els.as_deref().unwrap_or(&[]);
        let (live_is_empty, dead) = if taken { (then.is_empty(), els_body) } else { (els_body.is_empty(), &then[..]) };
        if has_functions(dead) {
            k += 1;
            continue;
        }
        var_names(dead, vars);
        let live = if taken { std::mem::take(then) } else { els.take().unwrap_or_default() };
        if live_is_empty {
            body.remove(k);
        } else {
            // (`cleanup` removes the braces when nothing is scoped to them)
            body[k] = Stmt::Block(live);
            k += 1;
        }
    }
}

fn has_functions(body: &[Stmt]) -> bool {
    let mut found = false;
    visit_nested(body, &mut |s| found |= matches!(s, Stmt::Func(_) | Stmt::Class(_)));
    visit_stmts(body, &mut |e| found |= matches!(e, Expr::Func(_) | Expr::Class(_)));
    // (`visit_stmts` looks into the methods of objects, not at them)
    visit_stmts(body, &mut |e| {
        found |= matches!(e, Expr::Object(ps) if ps.iter().any(|p| matches!(p, Prop::Method(..))))
    });
    found
}

/// The names declared with `var` anywhere in `body`.
pub(super) fn var_names(body: &[Stmt], names: &mut Vec<String>) {
    let mut add = |p: &Pattern| names.extend(super::exec::pattern_names(p));
    visit_nested(body, &mut |s| match s {
        Stmt::Decl(DeclKind::Var, ds) | Stmt::For(Some(ForInit::Decl(DeclKind::Var, ds)), ..) => {
            ds.iter().for_each(|(p, _)| add(p))
        }
        Stmt::ForIn(b, ..) | Stmt::ForOf(b, ..) if b.decl == Some(DeclKind::Var) => add(&b.pat),
        _ => {}
    });
}

/// Visit every statement of `body`, nested ones included (not into
/// functions).
pub(super) fn visit_nested(body: &[Stmt], f: &mut dyn FnMut(&Stmt)) {
    for s in body {
        f(s);
        match s {
            Stmt::If(_, a, b) => {
                visit_nested(a, f);
                visit_nested(b.as_deref().unwrap_or(&[]), f);
            }
            Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(_, _, _, b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _)
            | Stmt::Block(b) => visit_nested(b, f),
            Stmt::Labeled(_, s) => visit_nested(std::slice::from_ref(&**s), f),
            Stmt::Switch(_, cases) => cases.iter().for_each(|c| visit_nested(&c.body, f)),
            Stmt::Try(b, c, fin) => {
                visit_nested(b, f);
                if let Some((_, cb)) = c {
                    visit_nested(cb, f);
                }
                visit_nested(fin.as_deref().unwrap_or(&[]), f);
            }
            _ => {}
        }
    }
}

/// Update statements are printed in postfix form.
fn prefix_updates(body: &mut [Stmt]) {
    for s in body.iter_mut() {
        match s {
            Stmt::Expr(Expr::Update { prefix, .. }) => *prefix = false,
            Stmt::For(_, _, Some(Expr::Update { prefix, .. }), _) => *prefix = false,
            _ => {}
        }
    }
}

/// Remove empty statements and placeholders.  `waits`: `return undefined` waits
/// for its value and `return` does not (in an asynchronous generator).
fn cleanup(body: &mut Vec<Stmt>, waits: bool) {
    body.retain(|s| !matches!(s, Stmt::Expr(Expr::Undefined) | Stmt::Expr(Expr::Internal(_))));
    for s in body.iter_mut() {
        if !waits && matches!(s, Stmt::Return(Some(Expr::Undefined))) {
            *s = Stmt::Return(None);
        }
    }
    // `let x;` stores `undefined`
    for s in body.iter_mut() {
        if let Stmt::Decl(DeclKind::Let, ds) = s {
            for (p, value) in ds {
                if single_target(p).is_some() && *value == Some(Expr::Undefined) {
                    *value = None;
                }
            }
        }
    }
    // `{ x; y; }` inside a block -> `x; y;` (nothing block-scoped in it)
    let scoped = |b: &[Stmt]| {
        b.iter().any(|s| matches!(s, Stmt::Decl(DeclKind::Let | DeclKind::Const, _) | Stmt::Func(_) | Stmt::Class(_)))
    };
    let mut k = 0;
    while k < body.len() {
        if matches!(&body[k], Stmt::Block(b) if !scoped(b)) {
            let Stmt::Block(b) = body.remove(k) else { unreachable!() };
            let n = b.len();
            body.splice(k..k, b);
            k += n;
        } else {
            k += 1;
        }
    }
    // `var a; var b;` -> `var a, b;`
    let bare = |s: &Stmt| matches!(s, Stmt::Decl(_, ds) if ds.iter().all(|(_, init)| init.is_none()));
    let mut k = 1;
    while k < body.len() {
        let merge = match (&body[k - 1], &body[k]) {
            (Stmt::Decl(a, _), Stmt::Decl(b, _)) => a == b && bare(&body[k - 1]) && bare(&body[k]),
            _ => false,
        };
        if merge {
            if let Stmt::Decl(_, ds) = body.remove(k) {
                if let Stmt::Decl(_, prev) = &mut body[k - 1] {
                    prev.extend(ds);
                }
            }
        } else {
            k += 1;
        }
    }
}

/// Drop `continue;` where the round of the loop ends anyway, like
/// [`strip_tail_return`].
fn strip_tail_continue(body: &mut Vec<Stmt>) {
    if matches!(body.last(), Some(Stmt::Continue(None))) {
        body.pop();
    }
    // (a branch that would be empty says more as it is)
    let inner = |b: &mut Vec<Stmt>| {
        if b.len() > 1 {
            strip_tail_continue(b);
        }
    };
    match body.last_mut() {
        Some(Stmt::Try(b, c, _)) => {
            inner(b);
            if let Some((_, cb)) = c {
                inner(cb);
            }
        }
        Some(Stmt::If(_, a, b)) => {
            inner(a);
            if let Some(b) = b {
                inner(b);
            }
        }
        _ => {}
    }
}

/// A jump after a `try` that never completes: `try { return; } finally {} break;`
fn unreached_jumps(body: &mut Vec<Stmt>) {
    let leaves = |s: &Stmt| match s {
        Stmt::Try(b, c, f) => {
            f.as_ref().is_some_and(|f| super::ast::block_terminates(f))
                || super::ast::block_terminates(b) && c.as_ref().map_or(true, |(_, c)| super::ast::block_terminates(c))
        }
        _ => false,
    };
    while matches!(&body[..], [.., before, Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None)] if leaves(before)) {
        body.pop();
    }
}

/// Conditions only test truthiness: `if (!!a)` -> `if (a)`.  Also drops
/// a `continue;` that ends a loop body.
fn bool_contexts(body: &mut [Stmt]) {
    for s in body.iter_mut() {
        let loop_body = match s {
            Stmt::While(_, b)
            | Stmt::DoWhile(b, _)
            | Stmt::For(_, _, _, b)
            | Stmt::ForIn(_, _, b)
            | Stmt::ForOf(_, _, b, _) => Some(b),
            _ => None,
        };
        if let Some(b) = loop_body {
            strip_tail_continue(b);
        }
        match s {
            Stmt::If(c, ..) | Stmt::While(c, _) | Stmt::DoWhile(_, c) | Stmt::For(_, Some(c), _, _) => truthy(c),
            _ => {}
        }
    }
}

/// How many `!` the conditions joined in `e` have.
fn negations(e: &Expr) -> usize {
    match e {
        Expr::Unary(UnOp::Not, x) => 1 + negations(x),
        Expr::Logical(LogOp::And | LogOp::Or, a, b) => negations(a) + negations(b),
        _ => 0,
    }
}

/// Simplify `e`, whose value is only tested for truthiness.
pub fn truthy(e: &mut Expr) {
    loop {
        match e {
            Expr::Unary(UnOp::Not, x) if matches!(**x, Expr::Unary(UnOp::Not, _)) => {
                let Expr::Unary(_, y) = std::mem::replace(&mut **x, Expr::Undefined) else { unreachable!() };
                *e = *y;
            }
            _ => break,
        }
    }
    match e {
        Expr::Unary(UnOp::Not, x) => {
            truthy(x);
            // `!(!a || b)` -> `a && !b`
            if matches!(**x, Expr::Logical(..)) && negations(x) > 0 {
                let other = super::control::negate_cond((**x).clone());
                if negations(&other) <= negations(x) {
                    *e = other;
                }
            }
        }
        Expr::Logical(LogOp::And | LogOp::Or, a, b) => {
            truthy(a);
            truthy(b);
        }
        Expr::Cond(t, a, b) => {
            truthy(t);
            truthy(a);
            truthy(b);
        }
        _ => {}
    }
}

/// `while (true) { if (!a) break; X }` -> `while (a) { X }`
fn tests_first(body: &mut [Stmt]) {
    for s in body.iter_mut() {
        let s = if let Stmt::Labeled(_, s) = s { &mut **s } else { s };
        let Stmt::While(always @ Expr::Bool(true), b) = s else { continue };
        let Some(Stmt::If(c, then, None)) = b.first() else { continue };
        if !matches!(then[..], [Stmt::Break(None)]) {
            continue;
        }
        let stays = super::control::negate_cond(c.clone());
        // (`!(++n > 3)` reads worse than the `if`)
        if !matches!(&stays, Expr::Unary(UnOp::Not, x) if matches!(**x, Expr::Bin(..))) {
            *always = stays;
            b.remove(0);
        }
    }
}

/// `if (a) { if (b) { X } }` -> `if (a && b) { X }`
fn merge_nested_ifs(body: &mut [Stmt]) {
    for s in body.iter_mut() {
        if let Stmt::If(c, then, None) = s {
            if matches!(then[..], [Stmt::If(_, _, None)]) {
                let Some(Stmt::If(inner, body, _)) = then.pop() else { unreachable!() };
                let outer = std::mem::replace(c, Expr::Undefined);
                *c = Expr::Logical(LogOp::And, Box::new(outer), Box::new(inner));
                *then = body;
            }
        }
    }
}

pub fn function_body(eng: &mut Eng, params: &mut [Param], body: &mut Vec<Stmt>) {
    recover_params(eng, params, body);
    // locals whose `let` may become a for-loop binding
    let mut mergeable = HashSet::new();
    let mut captured = HashSet::new();
    for (i, vd) in eng.f.vardefs.iter().enumerate() {
        let n = eng.env.vardef_names.get(i).cloned().unwrap_or_default();
        if vd.is_captured {
            captured.insert(n);
        } else {
            mergeable.insert(n);
        }
    }
    for n in &captured {
        mergeable.remove(n);
    }
    // closures see one binding per iteration: only `for (let ...)` does that
    let mut rounds = Rounds { shared: captured, renewed: HashMap::new() };
    for (i, stored) in eng.per_iteration() {
        let name = |i: usize| eng.env.vardef_names.get(i).cloned();
        let Some(n) = name(i) else { continue };
        mergeable.insert(n.clone());
        rounds.shared.remove(&n);
        rounds.renewed.insert(n, stored.map(|s| s.into_iter().filter_map(name).collect()));
    }
    // trailing `return;` / `return this;` in constructors
    if matches!(eng.role, Role::ClassCtor { .. }) && matches!(body.last(), Some(Stmt::Return(Some(Expr::This)))) {
        body.pop();
    }
    fold_temporaries(&mut eng.uses_tmp, &eng.copies, body);
    let mut vars = Vec::new();
    let waits = eng.f.flags.func_kind == 3;
    walk_blocks_mut(body, &mut |b| {
        effect_statements(b);
        drop_dead_branches(b, &mut vars);
    });
    strip_tail_return(body);
    walk_blocks_mut(body, &mut |b| {
        continue_to_else(b);
        cleanup(b, waits);
        tests_first(b);
        form_for_loops(b, &mergeable, &rounds);
        renewed_loops(b, &rounds);
        while_to_for(b, &mergeable);
        absorb_inits(b);
        prefix_updates(b);
        merge_nested_ifs(b);
    });
    let mut labels = eng.label_count;
    walk_blocks_mut(body, &mut |b| {
        for s in b.iter_mut() {
            end_rounds(s, &rounds, &mut labels);
        }
    });
    eng.label_count = labels;
    walk_blocks_mut(body, &mut |b| b.iter_mut().for_each(own_label));
    // (the passes of an enclosing block still change the inner ones)
    walk_blocks_mut(body, &mut |b| {
        unreached_jumps(b);
        bool_contexts(b);
    });
    walk_blocks_mut(body, &mut |b| {
        for s in b.iter_mut() {
            if let Stmt::Continue(l) = s {
                *l = l.take().filter(|l| l != OWN_CONTINUE).map(|l| l.trim_start_matches(ROUND_END).to_string());
            }
        }
    });
    // locals that are used but never declared
    let used = used_ids(body);
    let param_names: HashSet<String> = params.iter().flat_map(|p| super::exec::pattern_names(&p.pat)).collect();
    let mut decls: Vec<(Pattern, Option<Expr>)> = Vec::new();
    let mut seen = HashSet::new();
    for i in eng.arg_count()..eng.f.vardefs.len() {
        if eng.declared.get(i).copied().unwrap_or(true) {
            continue;
        }
        let n = eng.env.vardef_names[i].clone();
        if n.starts_with('<')
            || n.starts_with('#')
            || n.contains('.')
            || n == "this"
            || n == "arguments"
            || n == "new.target"
        {
            continue;
        }
        if eng.f.vardefs[i].var_kind == 3 || param_names.contains(&n) || !used.contains(&n) || !seen.insert(n.clone()) {
            continue;
        }
        if declared_somewhere(body, &n) {
            continue;
        }
        if eng.hoisted.contains(&i) {
            vars.push(n);
            continue;
        }
        decls.push((Pattern::Target(Box::new(Expr::Id(n))), None));
    }
    for t in eng.uses_tmp.clone() {
        // a temporary that is only written keeps nothing but the effect
        if unread_tmp(body, &t) {
            continue;
        }
        decls.push((Pattern::Target(Box::new(Expr::Id(t))), None));
    }
    if !decls.is_empty() {
        body.insert(0, Stmt::Decl(DeclKind::Let, decls));
    }
    // a `var` of a script makes a global, used or not
    vars.retain(|n| {
        (eng.role == Role::Script || used.contains(n)) && !param_names.contains(n) && !declared_somewhere(body, n)
    });
    vars.sort_unstable();
    vars.dedup();
    if !vars.is_empty() {
        let bare = vars.into_iter().map(|n| (Pattern::Target(Box::new(Expr::Id(n))), None)).collect();
        body.insert(0, Stmt::Decl(DeclKind::Var, bare));
    }
}

/// `L1: switch (x) { ... break L1; ... }` -> without the label, if every use
/// of it is a `break` of the loop or `switch` itself.
fn own_label(s: &mut Stmt) {
    fn breaks<'a>(body: &'a mut [Stmt], label: &str, own: &mut Vec<&'a mut Option<String>>) {
        for s in body {
            match s {
                Stmt::Break(l) if l.as_deref() == Some(label) => own.push(l),
                Stmt::If(_, a, b) => {
                    breaks(a, label, own);
                    breaks(b.as_deref_mut().unwrap_or_default(), label, own);
                }
                Stmt::Block(b) => breaks(b, label, own),
                Stmt::Try(b, c, f) => {
                    breaks(b, label, own);
                    breaks(c.as_mut().map(|c| &mut c.1[..]).unwrap_or_default(), label, own);
                    breaks(f.as_deref_mut().unwrap_or_default(), label, own);
                }
                _ => {}
            }
        }
    }
    let Stmt::Labeled(label, inner) = s else { return };
    let mut uses = 0;
    visit_nested(std::slice::from_ref(&**inner), &mut |s| {
        uses += usize::from(matches!(s, Stmt::Break(Some(l)) | Stmt::Continue(Some(l)) if l.ends_with(&*label)));
    });
    let mut own = Vec::new();
    match &mut **inner {
        Stmt::Switch(_, cases) => cases.iter_mut().for_each(|c| breaks(&mut c.body, label, &mut own)),
        Stmt::While(_, b)
        | Stmt::DoWhile(b, _)
        | Stmt::For(_, _, _, b)
        | Stmt::ForIn(_, _, b)
        | Stmt::ForOf(_, _, b, _) => breaks(b, label, &mut own),
        _ => return,
    }
    if own.len() == uses {
        own.into_iter().for_each(|l| *l = None);
        *s = std::mem::replace(&mut **inner, Stmt::Block(Vec::new()));
    }
}

/// Drop `return;` where the function ends anyway: at the end of the body
/// and of the blocks that end it (`try`, `catch`, both `if` branches).
/// Never inside `finally`, where `return` discards a pending exception.
fn strip_tail_return(body: &mut Vec<Stmt>) {
    if matches!(body.last(), Some(Stmt::Return(None))) {
        body.pop();
    }
    match body.last_mut() {
        Some(Stmt::Try(b, c, _)) => {
            strip_tail_return(b);
            if let Some((_, cb)) = c {
                strip_tail_return(cb);
            }
        }
        Some(Stmt::If(_, a, b)) => {
            strip_tail_return(a);
            if let Some(b) = b {
                strip_tail_return(b);
            }
        }
        Some(Stmt::Block(b)) => strip_tail_return(b),
        // only the last clause: in the others `return` stops the fallthrough
        Some(Stmt::Switch(_, cases)) => {
            if let Some(c) = cases.last_mut() {
                strip_tail_return(&mut c.body);
            }
        }
        _ => {}
    }
}

/// The value of the statement `name = value;`.
fn stored<'a>(s: &'a Stmt, name: &str) -> Option<&'a Expr> {
    match s {
        Stmt::Expr(Expr::Assign("", t, v)) => match &**t {
            Pattern::Target(x) if is_id(x, name) => Some(v),
            _ => None,
        },
        _ => None,
    }
}

fn is_id(e: &Expr, name: &str) -> bool {
    matches!(e, Expr::Id(n) if n == name)
}

/// How often `name` occurs, assignments included.
fn uses_of(body: &[Stmt], name: &str) -> usize {
    let mut uses = 0;
    visit_stmts(body, &mut |e| uses += usize::from(is_id(e, name)));
    uses
}

/// Remove temporaries that hold a value for its next use only:
///   `t = f(); if (t) { ... } t;` -> `if (f()) { ... }`
///   `if (a) { t = b; } else { t = c; } return t;` -> `return` in both
///   `t = a.b; if (t == null) { return; } return t.f();` -> `return a.b?.f()`
/// `copies` are those that were only made to find such forms.
fn fold_temporaries(tmps: &mut Vec<String>, copies: &[(String, Expr)], body: &mut Vec<Stmt>) {
    loop {
        let before = tmps.len();
        tmps.retain(|t| {
            walk_blocks_mut(body, &mut |b| b.retain(|s| !matches!(s, Stmt::Expr(e) if is_id(e, t))));
            if unread_tmp(body, t) {
                return false;
            }
            let uses = uses_of(body, t);
            let mut done = optional_chain(body, t, uses, true);
            walk_blocks_mut(body, &mut |b| {
                done = done
                    || use_directly(b, t, uses)
                    || use_first(b, t, uses)
                    || return_directly(b, t, uses)
                    || optional_chain(b, t, uses, false)
                    || short_circuit(b, t, uses);
            });
            !done
        });
        if tmps.len() == before {
            break;
        }
    }
    for (t, e) in copies.iter().rev() {
        let Some(at) = tmps.iter().position(|x| x == t) else { continue };
        tmps.remove(at);
        walk_blocks_mut(body, &mut |b| b.retain(|s| stored(s, t).is_none()));
        Put(t, e).stmts(body);
    }
    walk_blocks_mut(body, &mut |b| {
        for s in b {
            if let Stmt::If(_, _, els) = s {
                if els.as_ref().is_some_and(|e| e.is_empty()) {
                    *els = None;
                }
            }
        }
    });
}

/// Puts an expression in place of a temporary, which functions inside may
/// have another of.
struct Put<'a>(&'a str, &'a Expr);

impl Walk for Put<'_> {
    fn func(&mut self, _: &mut FuncDef) {}

    fn class(&mut self, c: &mut ClassDef) {
        if let Some(e) = &mut c.extends {
            self.expr(e);
        }
        c.members.iter_mut().for_each(|m| self.key(&mut m.key));
    }

    fn expr(&mut self, e: &mut Expr) {
        if is_id(e, self.0) {
            *e = self.1.clone();
        } else {
            walk::expr(self, e);
        }
    }
}

/// `t = e; if (t) ...` with no other use of `t`.
fn use_directly(b: &mut Vec<Stmt>, t: &str, uses: usize) -> bool {
    let tests = |c: &Expr| is_id(c, t) || matches!(c, Expr::Unary(UnOp::Not, x) if is_id(x, t));
    let at = b.windows(2).position(|w| stored(&w[0], t).is_some() && matches!(&w[1], Stmt::If(c, ..) if tests(c)));
    let Some(k) = at.filter(|_| uses == 2) else { return false };
    if let (Stmt::Expr(Expr::Assign(_, _, v)), Stmt::If(c, ..)) = (b.remove(k), &mut b[k]) {
        *c = if is_id(c, t) { *v } else { negate(*v) };
    }
    true
}

/// `t = e; return t.f(x);`: `t` is the first thing evaluated.
fn use_first(b: &mut Vec<Stmt>, t: &str, uses: usize) -> bool {
    fn first<'a>(e: &'a mut Expr, t: &str) -> Option<&'a mut Expr> {
        let (x, holds) = match e {
            Expr::Member { obj, .. } | Expr::Index { obj, .. } | Expr::Private { obj, .. } => (obj, true),
            // (`t(x)` has no `this`, which `a.b(x)` would have)
            Expr::Call { callee: x, .. } | Expr::OptChain(x) | Expr::Unary(UnOp::Delete, x) => (x, false),
            Expr::Logical(_, x, _) => (x, true),
            _ => return None,
        };
        if is_id(x, t) {
            return holds.then_some(x);
        }
        first(x, t)
    }
    if uses != 2 {
        return false;
    }
    let Some(k) = b.iter().position(|s| stored(s, t).is_some()) else { return false };
    let Some(value) = stored(&b[k], t).cloned() else { return false };
    let Some(Stmt::Return(Some(e)) | Stmt::Expr(e)) = b.get_mut(k + 1) else { return false };
    let Some(place) = first(e, t) else { return false };
    *place = value;
    b.remove(k);
    true
}

/// `return t` after an `if` whose branches end with the assignments to `t`.
fn return_directly(b: &mut Vec<Stmt>, t: &str, uses: usize) -> bool {
    fn ends(b: &[Stmt], t: &str) -> Option<usize> {
        match b.last()? {
            s if stored(s, t).is_some() => Some(1),
            Stmt::If(_, x, Some(y)) => Some(ends(x, t)? + ends(y, t)?),
            s => s.terminates().then_some(0),
        }
    }
    fn rewrite(b: &mut Vec<Stmt>, t: &str) {
        match b.last_mut() {
            Some(Stmt::If(_, x, els @ Some(_))) => {
                rewrite(x, t);
                let mut y = els.take().unwrap_or_default();
                rewrite(&mut y, t);
                if block_names(&y).is_empty() {
                    b.extend(y);
                } else {
                    *els = Some(y);
                }
            }
            Some(s) if stored(s, t).is_some() => {
                if let Stmt::Expr(Expr::Assign(_, _, v)) = std::mem::replace(s, Stmt::Return(None)) {
                    *s = Stmt::Return(Some(*v));
                }
            }
            _ => {}
        }
    }
    let [before @ .., Stmt::Return(Some(e))] = b.as_slice() else { return false };
    if !is_id(e, t) || !matches!(before.last(), Some(Stmt::If(..))) || ends(before, t) != Some(uses - 1) {
        return false;
    }
    b.pop();
    rewrite(b, t);
    true
}

/// What `if (c)` asks about `t`: its truth or `t == null`, and the answer.
fn asks(c: &Expr, t: &str) -> Option<(bool, bool)> {
    match c {
        Expr::Unary(UnOp::Not, x) if is_id(x, t) => Some((false, false)),
        Expr::Bin(BinOp::Eq, x, y) if is_id(x, t) && **y == Expr::Null => Some((true, true)),
        Expr::Bin(BinOp::Neq, x, y) if is_id(x, t) && **y == Expr::Null => Some((true, false)),
        x => is_id(x, t).then_some((false, true)),
    }
}

/// `t = a.b; if (t == null) { return; } return t.c();` -> `return a.b?.c();`
/// Without the second `return` it must be the end of the function.
fn optional_chain(b: &mut Vec<Stmt>, t: &str, uses: usize, tail: bool) -> bool {
    if uses != 3 {
        return false;
    }
    let Some(k) = b.iter().position(|s| stored(s, t).is_some()) else { return false };
    let [Stmt::If(c, then, None), last, after @ ..] = &b[k + 1..] else { return false };
    let chain = match last {
        Stmt::Return(Some(e)) => e,
        Stmt::Expr(e) if after.first().map_or(tail, |s| matches!(s, Stmt::Return(None))) => e,
        _ => return false,
    };
    // (`delete a?.b` is `true` without `a`)
    let (chain, deletes) = match chain {
        Expr::Unary(UnOp::Delete, x) => (&**x, true),
        e => (e, false),
    };
    let leaves = match then.as_slice() {
        [Stmt::Return(None)] => !deletes || matches!(last, Stmt::Expr(_)),
        [Stmt::Return(Some(Expr::Undefined))] => !deletes,
        [Stmt::Return(Some(Expr::Bool(true)))] => deletes,
        _ => false,
    };
    if !leaves || asks(c, t) != Some((true, true)) {
        return false;
    }
    let Some(Expr::Assign(_, _, value)) = (match &b[k] {
        Stmt::Expr(e) => Some(e),
        _ => None,
    }) else {
        return false;
    };
    // (with the value in place, `a.b?.(x)` is recognised)
    let mut whole = chain.clone();
    super::control::replace_expr(&mut whole, &Expr::id(t), value);
    let found = super::control::make_optional(&whole, value);
    let Some(e) = found else { return false };
    let mut e = Expr::OptChain(Box::new(e));
    if deletes {
        e = Expr::Unary(UnOp::Delete, Box::new(e));
    }
    b[k] = if matches!(last, Stmt::Return(_)) { Stmt::Return(Some(e)) } else { Stmt::Expr(e) };
    b.drain(k + 1..k + 3);
    true
}

/// The value returned by statements that do nothing else.
fn returned(b: &[Stmt]) -> Option<Expr> {
    match b {
        [Stmt::Return(Some(e))] => Some(e.clone()),
        [Stmt::If(c, x, None), rest @ ..] if !rest.is_empty() => cond_of(c, returned(x)?, returned(rest)?),
        [Stmt::If(c, x, Some(y))] => cond_of(c, returned(x)?, returned(y)?),
        _ => None,
    }
}

fn cond_of(c: &Expr, a: Expr, b: Expr) -> Option<Expr> {
    Some(match c {
        Expr::Unary(UnOp::Not, c) => Expr::Cond(c.clone(), Box::new(b), Box::new(a)),
        c => Expr::Cond(Box::new(c.clone()), Box::new(a), Box::new(b)),
    })
}

/// `t = a; if (!t) { return b; } return t;` -> `return a || b;`
fn short_circuit(b: &mut Vec<Stmt>, t: &str, uses: usize) -> bool {
    if uses != 3 {
        return false;
    }
    let Some(k) = b.iter().position(|s| stored(s, t).is_some()) else { return false };
    let [Stmt::If(c, then, None), rest @ ..] = &b[k + 1..] else { return false };
    let Some((null, answer)) = asks(c, t) else { return false };
    let own = |b: &[Stmt]| matches!(b, [Stmt::Return(Some(e))] if is_id(e, t));
    // is the other value returned for this answer?
    let (other, answer) = match (own(then), own(rest)) {
        (false, true) => (returned(then), answer),
        (true, false) => (returned(rest), !answer),
        _ => return false,
    };
    let op = match (null, answer) {
        (true, true) => LogOp::Nullish,
        (true, false) => return false,
        (false, true) => LogOp::And,
        (false, false) => LogOp::Or,
    };
    let (Some(other), Some(value)) = (other, stored(&b[k], t).cloned()) else { return false };
    b.truncate(k);
    b.push(Stmt::Return(Some(Expr::Logical(op, Box::new(value), Box::new(other)))));
    true
}

/// Is the temporary `name` only ever assigned?  Then its assignments
/// become plain expression statements.
fn unread_tmp(body: &mut Vec<Stmt>, name: &str) -> bool {
    let is_store = |s: &Stmt| stored(s, name).is_some();
    let mut stores = 0usize;
    let mut count = |b: &mut Vec<Stmt>| stores += b.iter().filter(|s| is_store(s)).count();
    walk_blocks_mut(body, &mut count);
    if uses_of(body, name) != stores {
        return false;
    }
    let mut rewrite = |b: &mut Vec<Stmt>| {
        for s in b.iter_mut() {
            if is_store(s) {
                if let Stmt::Expr(Expr::Assign(_, _, e)) = std::mem::replace(s, Stmt::Block(Vec::new())) {
                    *s = Stmt::Expr(*e);
                }
            }
        }
    };
    walk_blocks_mut(body, &mut rewrite);
    true
}

/// Is `name` declared by some statement in `body` (any depth)?
fn declared_somewhere(body: &[Stmt], name: &str) -> bool {
    fn in_decl(ds: &[(Pattern, Option<Expr>)], name: &str) -> bool {
        ds.iter().any(|(p, _)| super::exec::pattern_names(p).iter().any(|n| n == name))
    }
    for s in body {
        let hit = match s {
            Stmt::Decl(_, ds) => in_decl(ds, name),
            Stmt::Func(f) => f.name.as_deref() == Some(name),
            Stmt::Class(c) => c.name.as_deref() == Some(name),
            Stmt::If(_, a, b) => declared_somewhere(a, name) || b.as_ref().is_some_and(|b| declared_somewhere(b, name)),
            Stmt::While(_, b) | Stmt::DoWhile(b, _) | Stmt::Block(b) => declared_somewhere(b, name),
            Stmt::For(init, _, _, b) => {
                matches!(init, Some(ForInit::Decl(_, ds)) if in_decl(ds, name)) || declared_somewhere(b, name)
            }
            Stmt::ForIn(bd, _, b) | Stmt::ForOf(bd, _, b, _) => {
                (bd.decl.is_some() && super::exec::pattern_names(&bd.pat).iter().any(|n| n == name))
                    || declared_somewhere(b, name)
            }
            Stmt::Labeled(_, s) => declared_somewhere(std::slice::from_ref(&**s), name),
            Stmt::Switch(_, cases) => cases.iter().any(|c| declared_somewhere(&c.body, name)),
            Stmt::Try(b, c, f) => {
                declared_somewhere(b, name)
                    || c.as_ref().is_some_and(|(p, cb)| {
                        p.as_ref().is_some_and(|p| super::exec::pattern_names(p).iter().any(|n| n == name))
                            || declared_somewhere(cb, name)
                    })
                    || f.as_ref().is_some_and(|f| declared_somewhere(f, name))
            }
            _ => false,
        };
        if hit {
            return true;
        }
    }
    false
}
