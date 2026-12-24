//! Last touches on the finished syntax tree of a script or module.  None
//! changes what the program does.

use std::collections::{HashMap, HashSet};

use super::ast::*;
use super::passes::{block_names, truthy, var_names};
use super::restore::{BlockFunctions, Constants};
use super::walk::Walk;
use crate::bytecode::value::Program;
use crate::bytecode::JsString;

pub(super) fn tidy(prog: &Program, body: &mut Vec<Stmt>) {
    Simplify.stmts(body);
    let mut constants = Constants::default();
    constants.stmts(body);
    if constants.found {
        Simplify.stmts(body);
    }
    // names such as `a$1` that the script itself uses (bundlers make them)
    let original = prog.atoms.user.iter().map(|s| s.to_string_lossy()).filter(|s| s.contains('$')).collect();
    let mut functions = BlockFunctions { original: &original };
    functions.stmts(body);
    functions.scope(body, &Names::default());
    let mut shorten = Shorten { original };
    let names = block_names(body);
    shorten.scope(body, names);
    shorten.each(body);
}

// --------------------------------------------------------- expressions --

/// Undo the ways minifiers and obfuscators spell simple expressions.
struct Simplify;

impl Walk for Simplify {
    fn expr(&mut self, e: &mut Expr) {
        super::walk::expr(self, e);
        simplify(e);
    }

    fn key(&mut self, k: &mut PropKey) {
        if let PropKey::Computed(x) = k {
            self.expr(x);
            // (these three mean something else without the brackets)
            let special = |s: &JsString| ["__proto__", "constructor", "prototype"].iter().any(|n| s.eq_str(n));
            if let Expr::Str(s) = &**x {
                if !special(s) {
                    *k = PropKey::Name(s.clone());
                }
            }
        }
    }
}

fn simplify(e: &mut Expr) {
    let take = |x: &mut Expr| std::mem::replace(x, Expr::Undefined);
    match e {
        // `"to" + "String"`, and `x + "a" + "b"`: `x + "a"` is a string
        Expr::Bin(BinOp::Add, a, b) => {
            let Expr::Str(end) = &**b else { return };
            match &mut **a {
                Expr::Str(start) => *e = Expr::Str(start.concat(end)),
                Expr::Bin(BinOp::Add, _, middle) => {
                    if let Expr::Str(start) = &**middle {
                        **middle = Expr::Str(start.concat(end));
                        *e = take(a);
                    }
                }
                _ => {}
            }
        }
        // `0 !== x` -> `x !== 0`
        Expr::Bin(op, a, b) if a.is_literal() && !b.is_literal() => {
            use BinOp::*;
            *op = match op {
                Eq | Neq | StrictEq | StrictNeq => *op,
                Lt => Gt,
                Gt => Lt,
                Lte => Gte,
                Gte => Lte,
                _ => return,
            };
            std::mem::swap(a, b);
        }
        // `!0` -> `true`
        Expr::Unary(UnOp::Not, x) => match &**x {
            Expr::Num(n) => *e = Expr::Bool(*n == 0.0 || n.is_nan()),
            Expr::Bool(b) => *e = Expr::Bool(!b),
            _ => truthy(x),
        },
        Expr::Unary(UnOp::Neg, x) => {
            if let Expr::Num(n) = &**x {
                *e = Expr::Num(-n);
            }
        }
        Expr::Cond(test, ..) => truthy(test),
        // `x["name"]` -> `x.name`
        Expr::Index { obj, index, optional } => {
            if let Expr::Str(name) = &**index {
                if name.is_well_formed() && super::names::is_identifier_name(&name.to_string_lossy()) {
                    let (name, optional) = (name.clone(), *optional);
                    *e = Expr::Member { obj: Box::new(take(obj)), name, optional };
                }
            }
        }
        _ => {}
    }
}

// --------------------------------------------------------------- names --

/// The names of a function's variables are made unique (`i`, `i$1`) because
/// their blocks are not known yet.  Now they are: `i$1` goes back to `i`
/// where its scope does not mention another `i`.
struct Shorten {
    original: HashSet<String>,
}

/// The names in a piece of code, and how often they occur.
#[derive(Default)]
pub(super) struct Names {
    pub used: HashMap<String, usize>,
    /// Functions, classes, imports and exports, which `RenameAll` leaves
    /// alone.
    pub fixed: HashMap<String, usize>,
}

impl Names {
    fn fix(&mut self, name: &str) {
        *self.fixed.entry(name.to_string()).or_default() += 1;
    }

    pub fn count(&self, name: &str) -> usize {
        self.used.get(name).unwrap_or(&0) + self.fixed.get(name).unwrap_or(&0)
    }
}

impl Walk for Names {
    fn id(&mut self, name: &mut String) {
        match self.used.get_mut(name) {
            Some(n) => *n += 1,
            None => {
                self.used.insert(name.clone(), 1);
            }
        }
    }

    fn func(&mut self, d: &mut FuncDef) {
        if let Some(n) = &d.name {
            self.fix(n);
        }
        super::walk::func(self, d);
    }

    fn class(&mut self, c: &mut ClassDef) {
        if let Some(n) = &c.name {
            self.fix(n);
        }
        super::walk::class(self, c);
    }

    fn stmt(&mut self, s: &mut Stmt) {
        match s {
            Stmt::Import(_, specs) => specs.iter().for_each(|s| self.fix(&s.local)),
            Stmt::ExportNames(names, None) => names.iter().for_each(|n| self.fix(&n.0)),
            _ => {}
        }
        super::walk::stmt(self, s);
    }
}

/// `i$1` -> `i`
pub(super) fn base_name(name: &str) -> Option<&str> {
    let (base, n) = name.rsplit_once('$')?;
    (!base.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(base)
}

/// The statement `let name = class own { ... }` of a scope.
fn declared_class<'a>(scope: &'a mut [Stmt], name: &str, own: &str) -> Option<&'a mut Stmt> {
    let found = |s: &Stmt| match s {
        Stmt::Decl(DeclKind::Let, ds) => match ds.as_slice() {
            [(Pattern::Target(t), Some(Expr::Class(c)))] => {
                matches!(&**t, Expr::Id(n) if n == name) && c.name.as_deref() == Some(own)
            }
            _ => false,
        },
        _ => false,
    };
    let body = match scope {
        [Stmt::Func(d)] => &mut d.body[..],
        [Stmt::Try(_, Some((_, cb)), _)] => &mut cb[..],
        body => body,
    };
    body.iter_mut().find(|s| found(s))
}

/// Several renamings at once (see `rename`).
pub(super) struct RenameAll(pub HashMap<String, String>);

impl Walk for RenameAll {
    fn id(&mut self, name: &mut String) {
        if let Some(to) = self.0.get(name) {
            *name = to.clone();
        }
    }
}

impl Shorten {
    /// Shorten the variables `declared` by the code `scope`, which is all
    /// that can refer to them.
    fn scope(&self, scope: &mut [Stmt], declared: impl IntoIterator<Item = String>) {
        let mut long: Vec<String> =
            declared.into_iter().filter(|n| base_name(n).is_some() && !self.original.contains(n)).collect();
        if long.is_empty() {
            return;
        }
        long.sort_unstable();
        long.dedup();
        let mut names = Names::default();
        names.stmts(scope);
        // direct `eval` sees every name
        if names.used.contains_key("eval") {
            return;
        }
        let mut to = HashMap::new();
        for n in long {
            let Some(base) = base_name(&n).map(str::to_string) else { continue };
            if names.fixed.contains_key(&n) {
                continue;
            }
            if names.count(&base) > 0 {
                // `let A$1 = class A { ... }` is `class A { ... }`: the
                // class sees its own `A`, all other code the variable
                let Some(slot) = declared_class(scope, &n, &base) else { continue };
                let mut inside = Names::default();
                inside.stmt(slot);
                // (the declaration itself mentions `A$1` once)
                if names.count(&base) != inside.count(&base) || inside.count(&n) != 1 {
                    continue;
                }
                let Stmt::Decl(_, ds) = slot else { unreachable!() };
                if let Some((_, Some(Expr::Class(c)))) = ds.pop() {
                    *slot = Stmt::Class(c);
                }
            }
            *names.used.entry(base.clone()).or_default() += 1;
            to.insert(n, base);
        }
        if !to.is_empty() {
            RenameAll(to).stmts(scope);
        }
    }

    /// The statements of a scope that was looked at as a whole.
    fn each(&mut self, body: &mut [Stmt]) {
        body.iter_mut().for_each(|s| self.stmt(s));
    }
}

impl Walk for Shorten {
    fn stmts(&mut self, body: &mut [Stmt]) {
        self.scope(body, block_names(body));
        self.each(body);
    }

    fn func(&mut self, d: &mut FuncDef) {
        let mut declared: Vec<String> = block_names(&d.body).into_iter().collect();
        var_names(&d.body, &mut declared);
        declared.extend(d.params.iter().flat_map(|p| super::exec::pattern_names(&p.pat)));
        if declared.iter().any(|n| base_name(n).is_some()) {
            // parameters and body are one scope; the function's own name
            // is outside it
            let empty = FuncDef {
                name: None,
                params: Vec::new(),
                body: Vec::new(),
                is_async: false,
                is_generator: false,
                style: d.style,
            };
            let mut inner = std::mem::replace(d, empty);
            let name = inner.name.take();
            let mut scope = [Stmt::Func(Box::new(inner))];
            self.scope(&mut scope, declared);
            let [Stmt::Func(inner)] = scope else { unreachable!() };
            *d = *inner;
            d.name = name;
        }
        for p in &mut d.params {
            self.pat(&mut p.pat);
            self.opt(&mut p.default);
        }
        self.each(&mut d.body);
    }

    fn stmt(&mut self, s: &mut Stmt) {
        let head = match s {
            Stmt::For(Some(ForInit::Decl(kind, ds)), ..) if *kind != DeclKind::Var => {
                ds.iter().flat_map(|(p, _)| super::exec::pattern_names(p)).collect()
            }
            Stmt::ForIn(b, ..) | Stmt::ForOf(b, ..) if !matches!(b.decl, None | Some(DeclKind::Var)) => {
                super::exec::pattern_names(&b.pat)
            }
            // the clauses share one scope
            Stmt::Switch(_, cases) => cases.iter().flat_map(|c| block_names(&c.body)).collect(),
            _ => Vec::new(),
        };
        self.scope(std::slice::from_mut(s), head);
        match s {
            Stmt::Switch(d, cases) => {
                self.expr(d);
                for c in cases {
                    self.opt(&mut c.test);
                    self.each(&mut c.body);
                }
            }
            Stmt::Try(b, handler, fin) => {
                self.stmts(b);
                if let Some((p, cb)) = handler.take() {
                    // the parameter and the variables of the block cannot
                    // have the same name
                    let mut declared: Vec<String> = block_names(&cb).into_iter().collect();
                    declared.extend(p.iter().flat_map(super::exec::pattern_names));
                    let mut scope = [Stmt::Try(Vec::new(), Some((p, cb)), None)];
                    self.scope(&mut scope, declared);
                    let [Stmt::Try(_, Some((mut p, mut cb)), _)] = scope else { unreachable!() };
                    if let Some(p) = &mut p {
                        self.pat(p);
                    }
                    self.each(&mut cb);
                    *handler = Some((p, cb));
                }
                if let Some(fb) = fin {
                    self.stmts(fb);
                }
            }
            s => super::walk::stmt(self, s),
        }
    }
}
