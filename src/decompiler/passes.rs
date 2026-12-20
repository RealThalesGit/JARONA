//! Clean-up passes over a decompiled function body.

use std::collections::HashSet;

use super::ast::*;
use super::engine::*;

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
                Some(ForInit::Expr(e)) => visit_expr(e, f),
                Some(ForInit::Decl(_, ds)) => {
                    for (p, v) in ds {
                        visit_pat(p, f);
                        if let Some(v) = v {
                            visit_expr(v, f);
                        }
                    }
                }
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
        Stmt::Labeled(_, s) | Stmt::Export(s) => visit_stmt(s, f),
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
                **s = v.pop().unwrap();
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
            | Stmt::ForOf(_, _, b, _) => tail_else(b),
            _ => {}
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
    match &**t {
        Expr::Seq(xs) if xs.len() == 2 && matches!(&xs[1], Expr::Id(n) if n == name) => assign_value(&xs[0]),
        x => assign_value(x).or_else(|| Some(x.clone())),
    }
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

/// Recover default values, rest parameters and destructuring patterns
/// from the prologue of `body`.
fn recover_params(params: &mut [Param], body: &mut Vec<Stmt>) {
    let names: Vec<String> = params.iter().map(|p| single_target(&p.pat).unwrap_or("").to_string()).collect();
    let k = 0;
    while k < body.len() {
        let (target, value) = match &body[k] {
            Stmt::Decl(_, ds) if ds.len() == 1 && ds[0].1.is_some() => (ds[0].0.clone(), ds[0].1.clone().unwrap()),
            Stmt::Expr(Expr::Assign("", p, v)) => ((**p).clone(), (**v).clone()),
            _ => break,
        };
        // rest parameter
        if let Expr::Raw(r) = &value {
            if r.starts_with("/*rest ") {
                if let Some(n) = single_target(&target) {
                    if let Some(i) = names.iter().position(|x| x == n) {
                        params[i].rest = true;
                    } else if let Some(last) = params.last_mut() {
                        last.pat = target.clone();
                        last.rest = true;
                    } else {
                        break;
                    }
                    body.remove(k);
                    continue;
                }
                break;
            }
        }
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
        if params[i].default.is_some() && default.is_some() {
            break;
        }
        match single_target(&target) {
            Some(n) if n == arg => {
                if default.is_some() {
                    params[i].default = default;
                }
                body.remove(k);
                continue;
            }
            Some(_) if !arg.starts_with("_arg") => break,
            _ => {}
        }
        if !arg.starts_with("_arg") {
            break;
        }
        params[i].pat = target;
        if default.is_some() {
            params[i].default = default;
        }
        body.remove(k);
    }
}

// ---------------------------------------------------------------- loops --

/// `let i = 0; for (; c; u) {}` -> `for (let i = 0; c; u) {}`
fn form_for_loops(body: &mut Vec<Stmt>) {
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
                !names.is_empty() && names.iter().all(|n| !later.contains(n))
            }
            _ => false,
        };
        if merge {
            let Stmt::Decl(kind, ds) = body.remove(k) else { unreachable!() };
            let target = match &mut body[k] {
                Stmt::Labeled(_, s) => &mut **s,
                s => s,
            };
            if let Stmt::For(init, ..) = target {
                *init = Some(ForInit::Decl(kind, ds));
            }
        }
        k += 1;
    }
}

/// Does `body` contain a `continue` that targets the loop owning it?
fn has_own_continue(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Continue(None) => true,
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
        let convert = match &body[k] {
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

/// Remove empty statements and placeholders.
fn cleanup(body: &mut Vec<Stmt>) {
    body.retain(|s| !matches!(s, Stmt::Expr(Expr::Undefined) | Stmt::Expr(Expr::Internal(_))));
    for s in body.iter_mut() {
        if matches!(s, Stmt::Return(Some(Expr::Undefined))) {
            *s = Stmt::Return(None);
        }
    }
}

/// `if (a) { if (b) { X } }` -> `if (a && b) { X }`
fn merge_nested_ifs(body: &mut [Stmt]) {
    for s in body.iter_mut() {
        if let Stmt::If(c, then, None) = s {
            if then.len() == 1 {
                if let Stmt::If(c2, t2, None) = &then[0] {
                    let nc = Expr::Logical(LogOp::And, Box::new(c.clone()), Box::new(c2.clone()));
                    let nt = t2.clone();
                    *c = nc;
                    *then = nt;
                }
            }
        }
    }
}

pub fn function_body(eng: &mut Eng, params: &mut [Param], body: &mut Vec<Stmt>) {
    recover_params(params, body);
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
    // trailing `return;` / `return this;` in constructors
    if matches!(eng.role, Role::ClassCtor { .. }) && matches!(body.last(), Some(Stmt::Return(Some(Expr::This)))) {
        body.pop();
    }
    if matches!(body.last(), Some(Stmt::Return(None))) {
        body.pop();
    }
    walk_blocks_mut(body, &mut |b| {
        continue_to_else(b);
        cleanup(b);
        form_for_loops(b);
        while_to_for(b, &mergeable);
        prefix_updates(b);
        merge_nested_ifs(b);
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
        decls.push((Pattern::Target(Box::new(Expr::Id(n))), None));
    }
    for t in eng.uses_tmp.clone() {
        decls.push((Pattern::Target(Box::new(Expr::Id(t))), None));
    }
    if !decls.is_empty() {
        body.insert(0, Stmt::Decl(DeclKind::Let, decls));
    }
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
