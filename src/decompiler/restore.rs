//! Puts back together what the source had in one place: functions declared
//! in blocks, which QuickJS creates twice, and the constants that
//! obfuscators move to a table.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::ast::*;
use super::passes::walk_blocks_mut;
use super::tidy::{base_name, Names, RenameAll};
use super::walk::{self, Walk};

// ------------------------------------------------- functions in blocks --

/// Outside strict mode, `{ function f() {} }` declares `f` in the block and
/// also a `var f`, which is set where the declaration stands.  The compiler
/// makes a function for each: `function f() {} var f$1 = function() {};`.
/// Written once, the declaration does both again.
pub(super) struct BlockFunctions<'a> {
    /// Names with a `$` that the script itself uses.
    pub original: &'a HashSet<String>,
}

/// A declaration in a block and the variable set to the same function.
struct Pair {
    block: String,
    var: String,
    /// The names in the scope the declaration goes to.
    inside: Names,
    /// It already is there.
    same_list: bool,
}

impl BlockFunctions<'_> {
    /// `body` is all the code of a function, `params` the names in its
    /// parameters.
    pub fn scope(&self, body: &mut Vec<Stmt>, params: &Names) {
        let mut pairs = Vec::new();
        walk_blocks_mut(body, &mut |b| self.pairs(b, &mut pairs));
        if pairs.is_empty() {
            return;
        }
        // the clauses of a `switch` share one scope
        walk_blocks_mut(body, &mut |b| {
            for s in b {
                let Stmt::Switch(_, cases) = s else { continue };
                let declared = |p: &&mut Pair| {
                    let named = |s: &Stmt| matches!(s, Stmt::Func(d) if d.name.as_ref() == Some(&p.block));
                    p.same_list && cases.iter().any(|c| c.body.iter().any(named))
                };
                let found: Vec<&mut Pair> = pairs.iter_mut().filter(declared).collect();
                for p in found {
                    p.inside = Names::default();
                    cases.iter_mut().for_each(|c| p.inside.stmts(&mut c.body));
                }
            }
        });
        let mut all = Names::default();
        all.stmts(body);
        if all.used.contains_key("eval") {
            return;
        }
        // the block's function is not used elsewhere, nor the variable there
        pairs.retain(|p| {
            all.used.get(&p.block) == p.inside.used.get(&p.block)
                && all.fixed.get(&p.block) == Some(&1)
                && !all.fixed.contains_key(&p.var)
                && p.inside.used.get(&p.var) == Some(&1)
        });
        let mut to = HashMap::new();
        for var in pairs.iter().map(|p| &p.var).collect::<BTreeSet<_>>() {
            let name = base_name(var).unwrap_or(var);
            let mut same: Vec<&String> = pairs.iter().filter(|p| p.var == *var).map(|p| &p.block).collect();
            same.push(var);
            // nothing else has that name
            let known: usize = same.iter().filter(|n| **n == name).map(|n| all.count(n)).sum();
            if all.count(name) == known && params.count(name) == 0 && same.iter().all(|n| params.count(n) == 0) {
                to.extend(same.into_iter().map(|n| (n.clone(), name.to_string())));
            }
        }
        if to.is_empty() {
            return;
        }
        walk_blocks_mut(body, &mut |b| {
            for i in (0..b.len()).rev() {
                let Stmt::Func(d) = &b[i] else { continue };
                let Some(name) = d.name.as_ref().and_then(|n| to.get(n)) else { continue };
                let (head, tail) = b.split_at_mut(i + 1);
                let Stmt::Func(d) = &mut head[i] else { continue };
                if let Some((slot, _)) = same_function(tail, d) {
                    d.name = Some(name.clone());
                    *slot = std::mem::replace(&mut head[i], Stmt::Block(Vec::new()));
                    b.remove(i);
                }
            }
        });
        RenameAll(to).stmts(body);
    }

    fn pairs(&self, b: &mut [Stmt], pairs: &mut Vec<Pair>) {
        for i in 0..b.len() {
            let (head, tail) = b.split_at_mut(i + 1);
            let Stmt::Func(d) = &head[i] else { continue };
            let Some((slot, inside)) = same_function(tail, d) else { continue };
            let (Some(block), Some((var, _))) = (d.name.clone(), assigned(slot)) else { continue };
            let var = var.to_string();
            // (declared in this very list: all of it is the scope)
            let same_list = inside.is_none();
            let inside = match inside {
                Some(mut names) => {
                    // the declaration goes there too
                    names.stmts(&mut d.body.clone());
                    names
                }
                None => {
                    let mut all = Names::default();
                    all.stmts(b);
                    all
                }
            };
            let same_name = base_name(&var).unwrap_or(&var) == base_name(&block).unwrap_or(&block);
            if same_name && !self.original.contains(&var) && !self.original.contains(&block) {
                pairs.push(Pair { block, var, inside, same_list });
            }
        }
    }
}

impl Walk for BlockFunctions<'_> {
    fn func(&mut self, d: &mut FuncDef) {
        walk::func(self, d);
        let mut params = Names::default();
        for p in &mut d.params {
            params.pat(&mut p.pat);
            params.opt(&mut p.default);
        }
        self.scope(&mut d.body, &params);
    }
}

/// `var name = function() {};` or `name = function() {};`
fn assigned(s: &Stmt) -> Option<(&str, &FuncDef)> {
    let (target, value) = match s {
        Stmt::Decl(DeclKind::Var, ds) => match ds.as_slice() {
            [(p, Some(v))] => (p, v),
            _ => return None,
        },
        Stmt::Expr(Expr::Assign("", p, v)) => (&**p, &**v),
        _ => return None,
    };
    match (target, value) {
        (Pattern::Target(t), Expr::Func(d)) => match &**t {
            Expr::Id(name) => Some((name, d)),
            _ => None,
        },
        _ => None,
    }
}

/// The statement of `body` that sets a variable to the function `d`, and the
/// names in its scope when that is not `body` itself.  Not looked for in
/// loops: there it would be made once per round.
fn same_function<'a>(body: &'a mut [Stmt], d: &FuncDef) -> Option<(&'a mut Stmt, Option<Names>)> {
    let sets = |s: &Stmt| {
        assigned(s).is_some_and(|(_, f)| {
            f.style == d.style
                && (f.is_async, f.is_generator) == (d.is_async, d.is_generator)
                && f.params == d.params
                && f.body == d.body
        })
    };
    if let Some(i) = body.iter().position(sets) {
        return Some((&mut body[i], None));
    }
    fn names_of<'b>(lists: impl Iterator<Item = &'b mut Vec<Stmt>>) -> Names {
        let mut names = Names::default();
        lists.for_each(|b| names.stmts(b));
        names
    }
    for s in body {
        let lists: Vec<&mut Vec<Stmt>> = match s {
            Stmt::If(_, a, b) => std::iter::once(a).chain(b).collect(),
            Stmt::Block(b) => vec![b],
            Stmt::Try(b, handler, fin) => {
                std::iter::once(b).chain(handler.as_mut().map(|(_, cb)| cb)).chain(fin).collect()
            }
            Stmt::Labeled(_, s) => {
                // (the label itself has no scope)
                match same_function(std::slice::from_mut(&mut **s), d) {
                    Some((slot, Some(names))) => return Some((slot, Some(names))),
                    _ => continue,
                }
            }
            Stmt::Switch(_, cases) => {
                // the clauses share one scope
                if let Some(c) = cases.iter().position(|c| c.body.iter().any(sets)) {
                    let names = names_of(cases.iter_mut().map(|c| &mut c.body));
                    let slot = cases[c].body.iter_mut().find(|s| sets(s))?;
                    return Some((slot, Some(names)));
                }
                cases.iter_mut().map(|c| &mut c.body).collect()
            }
            _ => continue,
        };
        for b in lists {
            if b.iter().any(sets) {
                let names = names_of(std::iter::once(&mut *b));
                return Some((b.iter_mut().find(|s| sets(s))?, Some(names)));
            }
            if let Some(found) = same_function(b, d) {
                return Some(found);
            }
        }
    }
    None
}

// ------------------------------------------------- tables of constants --

/// `const t = [0, 1, "length", ...]; a[t[2]] > t[0]` -> `a["length"] > 0`:
/// obfuscators collect the constants of a script like this.  Only for lists
/// nobody would write by hand: numbers mixed with strings, where every use
/// takes one element by its number.
#[derive(Default)]
pub(super) struct Constants {
    /// A table was replaced.
    pub found: bool,
}

/// Fewer elements, or uses, are left alone.
const TABLE: usize = 8;

/// The uses of the table `name`.
struct Uses<'a> {
    name: &'a str,
    values: Vec<Expr>,
    /// Replace the elements read, instead of counting them.
    replace: bool,
    elements: usize,
    others: usize,
}

impl Uses<'_> {
    fn element(&self, e: &Expr) -> Option<&Expr> {
        let Expr::Index { obj, index, optional: false } = e else { return None };
        match (&**obj, &**index) {
            (Expr::Id(t), Expr::Num(n)) if t == self.name && n.fract() == 0.0 && *n >= 0.0 => {
                self.values.get(*n as usize)
            }
            _ => None,
        }
    }
}

impl Walk for Uses<'_> {
    fn id(&mut self, name: &mut String) {
        self.others += usize::from(name == self.name);
    }

    fn func(&mut self, d: &mut FuncDef) {
        self.others += usize::from(d.name.as_deref() == Some(self.name));
        walk::func(self, d);
    }

    fn class(&mut self, c: &mut ClassDef) {
        self.others += usize::from(c.name.as_deref() == Some(self.name));
        walk::class(self, c);
    }

    fn stmt(&mut self, s: &mut Stmt) {
        if let Stmt::ExportNames(names, None) = s {
            self.others += names.iter().filter(|n| n.0 == self.name).count();
        }
        walk::stmt(self, s);
    }

    fn pat(&mut self, p: &mut Pattern) {
        match p {
            // written, not read
            Pattern::Target(e) => walk::expr(self, e),
            Pattern::Array(..) | Pattern::Object(..) => walk::pat(self, p),
        }
    }

    fn expr(&mut self, e: &mut Expr) {
        if let Some(v) = self.element(e) {
            if self.replace {
                *e = v.clone();
            }
            self.elements += 1;
            return;
        }
        match e {
            // (`t[0]()` passes the table as `this`)
            Expr::Update { arg: x, .. } | Expr::Unary(UnOp::Delete, x) => walk::expr(self, x),
            Expr::Call { callee, args, .. } => {
                walk::expr(self, callee);
                self.exprs(args);
            }
            Expr::Tagged(f, _, args) => {
                walk::expr(self, f);
                self.exprs(args);
            }
            e => walk::expr(self, e),
        }
    }
}

/// The name and the elements of a table declared by `s`.
fn table(s: &Stmt) -> Option<(&str, &[Option<Expr>])> {
    let Stmt::Decl(DeclKind::Const | DeclKind::Let, ds) = s else { return None };
    let [(Pattern::Target(t), Some(Expr::Array(items)))] = ds.as_slice() else { return None };
    let Expr::Id(name) = &**t else { return None };
    let some = |f: fn(&Expr) -> bool| items.iter().flatten().any(f);
    let mixed = some(|e| matches!(e, Expr::Num(_))) && some(|e| matches!(e, Expr::Str(_)));
    let literals = items.iter().all(|e| e.as_ref().is_some_and(Expr::is_literal));
    (items.len() >= TABLE && mixed && literals).then_some((name.as_str(), items))
}

impl Constants {
    /// Replace the tables declared in the block `body`.
    fn tables(&mut self, body: &mut [Stmt]) {
        for i in 0..body.len() {
            let Some((name, items)) = table(&body[i]) else { continue };
            let (name, values) = (name.to_string(), items.iter().flatten().cloned().collect());
            let mut uses = Uses { name: &name, values, replace: false, elements: 0, others: 0 };
            uses.stmts(body);
            // (the other one is the declaration)
            if uses.others == 1 && uses.elements >= TABLE {
                self.found = true;
                uses.replace = true;
                uses.stmts(body);
            }
        }
    }
}

impl Walk for Constants {
    fn stmts(&mut self, body: &mut [Stmt]) {
        self.tables(body);
        body.iter_mut().for_each(|s| self.stmt(s));
    }

    fn stmt(&mut self, s: &mut Stmt) {
        match s {
            // the clauses share one scope: a table in one may be used in another
            Stmt::Switch(d, cases) => {
                self.expr(d);
                for c in cases {
                    self.opt(&mut c.test);
                    c.body.iter_mut().for_each(|s| self.stmt(s));
                }
            }
            s => walk::stmt(self, s),
        }
    }
}
