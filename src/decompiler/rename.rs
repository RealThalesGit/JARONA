//! Renaming of one variable in a statement list, nested functions included.

use super::ast::*;

/// Replace every reference to (and declaration of) `from` by `to`.  The
/// caller makes sure that no nested scope declares either name for a
/// variable of its own.
pub(super) fn rename(body: &mut [Stmt], from: &str, to: &str) {
    Rename { from, to }.stmts(body);
}

struct Rename<'a> {
    from: &'a str,
    to: &'a str,
}

impl Rename<'_> {
    fn stmts(&self, body: &mut [Stmt]) {
        body.iter_mut().for_each(|s| self.stmt(s));
    }

    fn opt(&self, e: &mut Option<Expr>) {
        if let Some(e) = e {
            self.expr(e);
        }
    }

    fn exprs(&self, xs: &mut [Expr]) {
        xs.iter_mut().for_each(|x| self.expr(x));
    }

    fn decls(&self, ds: &mut [(Pattern, Option<Expr>)]) {
        for (p, v) in ds {
            self.pat(p);
            self.opt(v);
        }
    }

    fn stmt(&self, s: &mut Stmt) {
        match s {
            Stmt::Expr(e) | Stmt::Throw(e) | Stmt::ExportDefault(e) => self.expr(e),
            Stmt::Return(e) => self.opt(e),
            Stmt::Decl(_, ds) => self.decls(ds),
            Stmt::If(c, a, b) => {
                self.expr(c);
                self.stmts(a);
                if let Some(b) = b {
                    self.stmts(b);
                }
            }
            Stmt::While(c, b) | Stmt::DoWhile(b, c) => {
                self.expr(c);
                self.stmts(b);
            }
            Stmt::For(init, c, u, b) => {
                match init {
                    Some(ForInit::Expr(e)) => self.expr(e),
                    Some(ForInit::Decl(_, ds)) => self.decls(ds),
                    None => {}
                }
                self.opt(c);
                self.opt(u);
                self.stmts(b);
            }
            Stmt::ForIn(bd, e, b) | Stmt::ForOf(bd, e, b, _) => {
                self.pat(&mut bd.pat);
                self.expr(e);
                self.stmts(b);
            }
            Stmt::Labeled(_, s) | Stmt::Export(s) => self.stmt(s),
            Stmt::Block(b) => self.stmts(b),
            Stmt::Switch(d, cases) => {
                self.expr(d);
                for c in cases {
                    self.opt(&mut c.test);
                    self.stmts(&mut c.body);
                }
            }
            Stmt::Try(b, c, fin) => {
                self.stmts(b);
                if let Some((p, cb)) = c {
                    if let Some(p) = p {
                        self.pat(p);
                    }
                    self.stmts(cb);
                }
                if let Some(fb) = fin {
                    self.stmts(fb);
                }
            }
            Stmt::Func(d) => self.func(d),
            Stmt::Class(c) => self.class(c),
            Stmt::Break(_)
            | Stmt::Continue(_)
            | Stmt::Import(..)
            | Stmt::ExportNames(..)
            | Stmt::ExportAll(..)
            | Stmt::Comment(_) => {}
        }
    }

    fn func(&self, d: &mut FuncDef) {
        for p in &mut d.params {
            self.pat(&mut p.pat);
            self.opt(&mut p.default);
        }
        self.stmts(&mut d.body);
    }

    fn class(&self, c: &mut ClassDef) {
        if let Some(e) = &mut c.extends {
            self.expr(e);
        }
        if let Some(k) = &mut c.constructor {
            self.func(k);
        }
        for m in &mut c.members {
            self.key(&mut m.key);
            match &mut m.kind {
                ClassMemberKind::Method(_, d) => self.func(d),
                ClassMemberKind::Field(x) => self.opt(x),
                ClassMemberKind::StaticBlock(b) => self.stmts(b),
            }
        }
    }

    fn key(&self, k: &mut PropKey) {
        if let PropKey::Computed(k) = k {
            self.expr(k);
        }
    }

    fn pat(&self, p: &mut Pattern) {
        let elem = |e: &mut PatElem| {
            self.pat(&mut e.pat);
            self.opt(&mut e.default);
        };
        let rest = match p {
            Pattern::Target(e) => return self.expr(e),
            Pattern::Array(els, rest) => {
                els.iter_mut().flatten().for_each(elem);
                rest
            }
            Pattern::Object(props, rest) => {
                for (k, e) in props {
                    self.key(k);
                    elem(e);
                }
                rest
            }
        };
        if let Some(r) = rest {
            self.pat(r);
        }
    }

    fn expr(&self, e: &mut Expr) {
        match e {
            Expr::Id(n) => {
                if n == self.from {
                    *n = self.to.to_string();
                }
            }
            Expr::Template(_, xs) | Expr::Seq(xs) | Expr::SuperCall(xs) => self.exprs(xs),
            Expr::Tagged(t, _, xs) => {
                self.expr(t);
                self.exprs(xs);
            }
            Expr::Array(xs) => xs.iter_mut().for_each(|x| self.opt(x)),
            Expr::Object(props) => {
                for p in props {
                    match p {
                        Prop::KeyValue(k, v) => {
                            self.key(k);
                            self.expr(v);
                        }
                        Prop::Shorthand(n) if n == self.from => {
                            let key = PropKey::Name(crate::bytecode::JsString::from_str(n));
                            *p = Prop::KeyValue(key, Expr::id(self.to));
                        }
                        Prop::Shorthand(_) => {}
                        Prop::Method(k, _, d) => {
                            self.key(k);
                            self.func(d);
                        }
                        Prop::Spread(x) | Prop::Proto(x) => self.expr(x),
                    }
                }
            }
            Expr::Func(d) => self.func(d),
            Expr::Class(c) => self.class(c),
            Expr::Spread(x)
            | Expr::Unary(_, x)
            | Expr::Await(x)
            | Expr::DynImport(x)
            | Expr::OptChain(x)
            | Expr::PrivateIn(_, x)
            | Expr::Update { arg: x, .. }
            | Expr::Member { obj: x, .. }
            | Expr::Private { obj: x, .. } => self.expr(x),
            Expr::Yield(x, _) => {
                if let Some(x) = x {
                    self.expr(x);
                }
            }
            Expr::Bin(_, a, b) | Expr::Logical(_, a, b) | Expr::Index { obj: a, index: b, .. } => {
                self.expr(a);
                self.expr(b);
            }
            Expr::Assign(_, p, v) => {
                self.pat(p);
                self.expr(v);
            }
            Expr::Cond(a, b, c) => {
                self.expr(a);
                self.expr(b);
                self.expr(c);
            }
            Expr::Call { callee, args, .. } | Expr::New(callee, args) => {
                self.expr(callee);
                self.exprs(args);
            }
            Expr::Undefined
            | Expr::Null
            | Expr::Bool(_)
            | Expr::Num(_)
            | Expr::BigInt(_)
            | Expr::Str(_)
            | Expr::This
            | Expr::Super
            | Expr::NewTarget
            | Expr::ImportMeta
            | Expr::Regex(..)
            | Expr::Raw(_)
            | Expr::Internal(_) => {}
        }
    }
}
