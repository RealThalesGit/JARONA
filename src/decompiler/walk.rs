//! Mutable walk over a syntax tree, nested functions included.

use super::ast::*;

/// Every method visits the parts of its node: override those of interest.
pub(super) trait Walk {
    /// A variable that is read, written or declared (not the names of
    /// functions and classes).
    fn id(&mut self, _name: &mut String) {}

    fn stmts(&mut self, body: &mut [Stmt]) {
        body.iter_mut().for_each(|s| self.stmt(s));
    }

    fn opt(&mut self, e: &mut Option<Expr>) {
        if let Some(e) = e {
            self.expr(e);
        }
    }

    fn exprs(&mut self, xs: &mut [Expr]) {
        xs.iter_mut().for_each(|x| self.expr(x));
    }

    fn decls(&mut self, ds: &mut [(Pattern, Option<Expr>)]) {
        for (p, v) in ds {
            self.pat(p);
            self.opt(v);
        }
    }

    fn stmt(&mut self, s: &mut Stmt) {
        stmt(self, s);
    }

    fn func(&mut self, d: &mut FuncDef) {
        func(self, d);
    }

    fn class(&mut self, c: &mut ClassDef) {
        class(self, c);
    }

    fn key(&mut self, k: &mut PropKey) {
        if let PropKey::Computed(k) = k {
            self.expr(k);
        }
    }

    fn elem(&mut self, e: &mut PatElem) {
        self.pat(&mut e.pat);
        self.opt(&mut e.default);
    }

    fn pat(&mut self, p: &mut Pattern) {
        pat(self, p);
    }

    fn expr(&mut self, e: &mut Expr) {
        expr(self, e);
    }
}

/// Visit the parts of a pattern.
pub(super) fn pat<W: Walk + ?Sized>(w: &mut W, p: &mut Pattern) {
    let rest = match p {
        Pattern::Target(e) => return w.expr(e),
        Pattern::Array(els, rest) => {
            els.iter_mut().flatten().for_each(|e| w.elem(e));
            rest
        }
        Pattern::Object(props, rest) => {
            for (k, e) in props {
                w.key(k);
                w.elem(e);
            }
            rest
        }
    };
    if let Some(r) = rest {
        w.pat(r);
    }
}

/// Visit the parts of a statement.
pub(super) fn stmt<W: Walk + ?Sized>(w: &mut W, s: &mut Stmt) {
    match s {
        Stmt::Expr(e) | Stmt::Throw(e) | Stmt::ExportDefault(e) => w.expr(e),
        Stmt::Return(e) => w.opt(e),
        Stmt::Decl(_, ds) => w.decls(ds),
        Stmt::If(c, a, b) => {
            w.expr(c);
            w.stmts(a);
            if let Some(b) = b {
                w.stmts(b);
            }
        }
        Stmt::While(c, b) | Stmt::DoWhile(b, c) => {
            w.expr(c);
            w.stmts(b);
        }
        Stmt::For(init, c, u, b) => {
            match init {
                Some(ForInit::Decl(_, ds)) => w.decls(ds),
                Some(ForInit::Expr(e)) => w.expr(e),
                None => {}
            }
            w.opt(c);
            w.opt(u);
            w.stmts(b);
        }
        Stmt::ForIn(bd, e, b) | Stmt::ForOf(bd, e, b, _) => {
            w.pat(&mut bd.pat);
            w.expr(e);
            w.stmts(b);
        }
        Stmt::Labeled(_, s) => w.stmt(s),
        Stmt::Block(b) => w.stmts(b),
        Stmt::Switch(d, cases) => {
            w.expr(d);
            for c in cases {
                w.opt(&mut c.test);
                w.stmts(&mut c.body);
            }
        }
        Stmt::Try(b, c, fin) => {
            w.stmts(b);
            if let Some((p, cb)) = c {
                if let Some(p) = p {
                    w.pat(p);
                }
                w.stmts(cb);
            }
            if let Some(fb) = fin {
                w.stmts(fb);
            }
        }
        Stmt::Func(d) => w.func(d),
        Stmt::Class(c) => w.class(c),
        Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Import(..)
        | Stmt::ExportNames(..)
        | Stmt::ExportAll(..)
        | Stmt::Comment(_) => {}
    }
}

/// Visit the parameters and the body of a function.
pub(super) fn func<W: Walk + ?Sized>(w: &mut W, d: &mut FuncDef) {
    for p in &mut d.params {
        w.pat(&mut p.pat);
        w.opt(&mut p.default);
    }
    w.stmts(&mut d.body);
}

/// Visit the parts of a class.
pub(super) fn class<W: Walk + ?Sized>(w: &mut W, c: &mut ClassDef) {
    if let Some(e) = &mut c.extends {
        w.expr(e);
    }
    if let Some(k) = &mut c.constructor {
        w.func(k);
    }
    for m in &mut c.members {
        w.key(&mut m.key);
        match &mut m.kind {
            ClassMemberKind::Method(_, d) => w.func(d),
            ClassMemberKind::Field(x) => w.opt(x),
            ClassMemberKind::StaticBlock(b) => w.stmts(b),
        }
    }
}

/// Visit the parts of an expression.
pub(super) fn expr<W: Walk + ?Sized>(w: &mut W, e: &mut Expr) {
    match e {
        Expr::Id(n) => w.id(n),
        Expr::Template(_, xs) | Expr::Seq(xs) | Expr::SuperCall(xs) => w.exprs(xs),
        Expr::Tagged(t, _, xs) => {
            w.expr(t);
            w.exprs(xs);
        }
        Expr::Array(xs) => xs.iter_mut().for_each(|x| w.opt(x)),
        Expr::Object(props) => {
            for p in props {
                match p {
                    Prop::KeyValue(k, v) => {
                        w.key(k);
                        w.expr(v);
                    }
                    Prop::Shorthand(n) => {
                        let mut local = n.clone();
                        w.id(&mut local);
                        if local != *n {
                            let key = PropKey::Name(crate::bytecode::JsString::from_str(n));
                            *p = Prop::KeyValue(key, Expr::Id(local));
                        }
                    }
                    Prop::Method(k, _, d) => {
                        w.key(k);
                        w.func(d);
                    }
                    Prop::Spread(x) | Prop::Proto(x) => w.expr(x),
                }
            }
        }
        Expr::Func(d) => w.func(d),
        Expr::Class(c) => w.class(c),
        Expr::Spread(x)
        | Expr::Unary(_, x)
        | Expr::Await(x)
        | Expr::DynImport(x)
        | Expr::OptChain(x)
        | Expr::PrivateIn(_, x)
        | Expr::Update { arg: x, .. }
        | Expr::Member { obj: x, .. }
        | Expr::Private { obj: x, .. } => w.expr(x),
        Expr::Yield(x, _) => {
            if let Some(x) = x {
                w.expr(x);
            }
        }
        Expr::Bin(_, a, b) | Expr::Logical(_, a, b) | Expr::Index { obj: a, index: b, .. } => {
            w.expr(a);
            w.expr(b);
        }
        Expr::Assign(_, p, v) => {
            w.pat(p);
            w.expr(v);
        }
        Expr::Cond(a, b, c) => {
            w.expr(a);
            w.expr(b);
            w.expr(c);
        }
        Expr::Call { callee, args, .. } | Expr::New(callee, args) => {
            w.expr(callee);
            w.exprs(args);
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
