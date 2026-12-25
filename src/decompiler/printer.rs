//! Pretty printer for the syntax tree.

use std::fmt::Write as _;

use super::ast::*;
use super::names::{is_identifier_name, is_index_string};
use crate::bytecode::jsstring::{escape_js, quote_js, Quote};
use crate::bytecode::numfmt::js_number;
use crate::bytecode::JsString;

const INDENT: &str = "  ";

// Precedence levels.
const P_SEQ: u8 = 1;
const P_ASSIGN: u8 = 2;
const P_COND: u8 = 3;
const P_UNARY: u8 = 16;
const P_POSTFIX: u8 = 17;
const P_NEW_NOARGS: u8 = 18;
const P_CALL: u8 = 19;
const P_PRIMARY: u8 = 20;

fn prec(e: &Expr) -> u8 {
    match e {
        Expr::Seq(v) if v.len() > 1 => P_SEQ,
        Expr::Assign(..) | Expr::Yield(..) | Expr::Spread(_) => P_ASSIGN,
        Expr::Func(f) if f.style == FuncStyle::Arrow => P_ASSIGN,
        Expr::Cond(..) => P_COND,
        Expr::Logical(op, ..) => op.prec(),
        Expr::Bin(op, ..) => op.prec(),
        Expr::Unary(..) | Expr::Await(_) => P_UNARY,
        Expr::Update { prefix: true, .. } => P_UNARY,
        Expr::Update { prefix: false, .. } => P_POSTFIX,
        Expr::Num(n) if *n < 0.0 || (*n == 0.0 && n.is_sign_negative()) => P_UNARY,
        Expr::BigInt(d) if d.starts_with('-') => P_UNARY,
        Expr::Call { .. } | Expr::New(..) | Expr::SuperCall(_) | Expr::Member { .. } | Expr::Index { .. } => P_CALL,
        Expr::Private { .. } | Expr::Tagged(..) | Expr::DynImport(_) => P_CALL,
        Expr::PrivateIn(..) => 11,
        Expr::Raw(_) => P_SEQ,
        _ => P_PRIMARY,
    }
}

/// The left-most sub-expression: decides whether a statement or arrow body
/// starting with this expression needs parentheses.
fn leftmost(e: &Expr) -> &Expr {
    match e {
        Expr::Member { obj, .. } | Expr::Index { obj, .. } | Expr::Private { obj, .. } => leftmost(obj),
        Expr::Call { callee, .. } => leftmost(callee),
        Expr::Tagged(tag, ..) => leftmost(tag),
        Expr::Bin(_, l, _) | Expr::Logical(_, l, _) => {
            if needs_parens_left(e, l) {
                e
            } else {
                leftmost(l)
            }
        }
        Expr::Cond(c, ..) if prec(c) > P_COND => leftmost(c),
        Expr::Update { prefix: false, arg, .. } => leftmost(arg),
        Expr::Seq(v) if !v.is_empty() => leftmost(&v[0]),
        Expr::Assign(_, p, _) => match &**p {
            Pattern::Target(t) => leftmost(t),
            _ => e,
        },
        _ => e,
    }
}

fn needs_parens_left(parent: &Expr, l: &Expr) -> bool {
    match parent {
        Expr::Bin(op, ..) => prec(l) < op.prec(),
        Expr::Logical(op, ..) => prec(l) < op.prec(),
        _ => false,
    }
}

fn starts_with_brace_or_function(e: &Expr) -> bool {
    match leftmost(e) {
        Expr::Object(_) | Expr::Class(_) => true,
        Expr::Func(f) => f.style != FuncStyle::Arrow,
        Expr::Assign(_, p, _) => matches!(**p, Pattern::Object(..)),
        _ => false,
    }
}

fn is_call_chain(e: &Expr) -> bool {
    match e {
        Expr::Call { .. } | Expr::SuperCall(_) | Expr::DynImport(_) => true,
        Expr::Member { obj, .. } | Expr::Index { obj, .. } | Expr::Private { obj, .. } => is_call_chain(obj),
        Expr::Tagged(t, ..) => is_call_chain(t),
        _ => false,
    }
}

/// Does the chain contain an optional link (`a?.b`)?
fn has_optional(e: &Expr) -> bool {
    match e {
        Expr::Member { obj, optional, .. }
        | Expr::Index { obj, optional, .. }
        | Expr::Private { obj, optional, .. } => *optional || has_optional(obj),
        Expr::Call { callee, optional, .. } => *optional || has_optional(callee),
        _ => false,
    }
}

struct Printer {
    out: String,
    level: usize,
}

impl Printer {
    fn new() -> Self {
        Printer { out: String::new(), level: 0 }
    }

    fn nl(&mut self) {
        self.out.push('\n');
        for _ in 0..self.level {
            self.out.push_str(INDENT);
        }
    }

    fn line_start(&mut self) {
        for _ in 0..self.level {
            self.out.push_str(INDENT);
        }
    }

    pub fn program(&mut self, body: &[Stmt]) {
        for s in body {
            self.stmt(s);
        }
    }

    fn block(&mut self, body: &[Stmt]) {
        self.out.push('{');
        if body.is_empty() {
            self.out.push('}');
            return;
        }
        self.out.push('\n');
        self.level += 1;
        for s in body {
            self.stmt(s);
        }
        self.level -= 1;
        self.line_start();
        self.out.push('}');
    }

    /// Body of a loop / if: always braced.
    fn sub_block(&mut self, body: &[Stmt]) {
        self.block(body);
    }

    pub fn stmt(&mut self, s: &Stmt) {
        self.line_start();
        self.stmt_inline(s);
        self.out.push('\n');
    }

    fn expr_stmt(&mut self, e: &Expr) {
        if starts_with_brace_or_function(e) || matches!(leftmost(e), Expr::Id(n) if n == "let") {
            self.out.push('(');
            self.expr(e, P_SEQ);
            self.out.push(')');
        } else {
            self.expr(e, P_SEQ);
        }
    }

    fn decl_list(&mut self, kind: DeclKind, decls: &[(Pattern, Option<Expr>)], no_in: bool) {
        self.out.push_str(kind.text());
        self.out.push(' ');
        for (i, (p, init)) in decls.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.pattern(p);
            if let Some(e) = init {
                self.out.push_str(" = ");
                self.expr_noin(e, P_ASSIGN, no_in);
            }
        }
    }

    fn stmt_inline(&mut self, s: &Stmt) {
        match s {
            Stmt::Expr(e) => {
                self.expr_stmt(e);
                self.out.push(';');
            }
            Stmt::Decl(kind, decls) => {
                self.decl_list(*kind, decls, false);
                self.out.push(';');
            }
            Stmt::Return(e) => {
                self.out.push_str("return");
                if let Some(e) = e {
                    self.out.push(' ');
                    self.expr(e, P_SEQ);
                }
                self.out.push(';');
            }
            Stmt::Throw(e) => {
                self.out.push_str("throw ");
                self.expr(e, P_SEQ);
                self.out.push(';');
            }
            Stmt::If(c, a, b) => {
                self.out.push_str("if (");
                self.expr(c, P_SEQ);
                self.out.push_str(") ");
                self.sub_block(a);
                if let Some(b) = b {
                    self.out.push_str(" else ");
                    if let [Stmt::If(..)] = b.as_slice() {
                        self.stmt_inline(&b[0]);
                    } else {
                        self.sub_block(b);
                    }
                }
            }
            Stmt::While(c, body) => {
                self.out.push_str("while (");
                self.expr(c, P_SEQ);
                self.out.push_str(") ");
                self.sub_block(body);
            }
            Stmt::DoWhile(body, c) => {
                self.out.push_str("do ");
                self.sub_block(body);
                self.out.push_str(" while (");
                self.expr(c, P_SEQ);
                self.out.push_str(");");
            }
            Stmt::For(init, test, update, body) => {
                self.out.push_str("for (");
                match init {
                    Some(ForInit::Decl(k, d)) => self.decl_list(*k, d, true),
                    Some(ForInit::Expr(e)) => self.expr_noin(e, P_SEQ, true),
                    None => {}
                }
                self.out.push(';');
                if let Some(t) = test {
                    self.out.push(' ');
                    self.expr(t, P_SEQ);
                }
                self.out.push(';');
                if let Some(u) = update {
                    self.out.push(' ');
                    self.expr(u, P_SEQ);
                }
                self.out.push_str(") ");
                self.sub_block(body);
            }
            Stmt::ForIn(b, obj, body) => {
                self.out.push_str("for (");
                self.for_binding(b);
                self.out.push_str(" in ");
                self.expr(obj, P_SEQ);
                self.out.push_str(") ");
                self.sub_block(body);
            }
            Stmt::ForOf(b, obj, body, is_await) => {
                self.out.push_str(if *is_await { "for await (" } else { "for (" });
                match (&b.decl, &b.pat) {
                    // (`for (async of` is no loop over `async`)
                    (None, Pattern::Target(t)) if matches!(&**t, Expr::Id(n) if n == "async") => {
                        self.out.push_str("\\u0061sync");
                    }
                    _ => self.for_binding(b),
                }
                self.out.push_str(" of ");
                self.expr(obj, P_ASSIGN);
                self.out.push_str(") ");
                self.sub_block(body);
            }
            Stmt::Break(l) => {
                self.out.push_str("break");
                if let Some(l) = l {
                    self.out.push(' ');
                    self.out.push_str(l);
                }
                self.out.push(';');
            }
            Stmt::Continue(l) => {
                self.out.push_str("continue");
                if let Some(l) = l {
                    self.out.push(' ');
                    self.out.push_str(l);
                }
                self.out.push(';');
            }
            // see `Eng::with_block`
            Stmt::Labeled(l, s) if l == "with" => {
                let Stmt::Block(b) = &**s else { return };
                self.out.push_str("with (");
                let body = match b.split_first() {
                    Some((Stmt::Expr(Expr::Spread(o)), body)) => {
                        self.expr(o, P_SEQ);
                        body
                    }
                    _ => b,
                };
                self.out.push_str(") ");
                self.block(body);
            }
            Stmt::Labeled(l, s) => {
                self.out.push_str(l);
                self.out.push_str(": ");
                self.stmt_inline(s);
            }
            Stmt::Block(b) => self.block(b),
            Stmt::Switch(d, cases) => {
                self.out.push_str("switch (");
                self.expr(d, P_SEQ);
                self.out.push_str(") {");
                self.level += 1;
                for c in cases {
                    self.nl();
                    match &c.test {
                        Some(t) => {
                            self.out.push_str("case ");
                            self.expr(t, P_SEQ);
                            self.out.push(':');
                        }
                        None => self.out.push_str("default:"),
                    }
                    self.level += 1;
                    for s in &c.body {
                        self.out.push('\n');
                        self.line_start();
                        self.stmt_inline(s);
                    }
                    self.level -= 1;
                }
                self.level -= 1;
                self.nl();
                self.out.push('}');
            }
            Stmt::Try(body, catch, finally) => {
                self.out.push_str("try ");
                self.block(body);
                if let Some((param, cbody)) = catch {
                    self.out.push_str(" catch ");
                    if let Some(p) = param {
                        self.out.push('(');
                        self.pattern(p);
                        self.out.push_str(") ");
                    }
                    self.block(cbody);
                }
                if let Some(f) = finally {
                    self.out.push_str(" finally ");
                    self.block(f);
                }
            }
            Stmt::Func(f) => self.function(f, true),
            Stmt::Class(c) => self.class(c),
            Stmt::Import(module, specs) => self.import(module, specs),
            Stmt::ExportNames(names, from) => {
                self.out.push_str("export {");
                for (i, (local, exported)) in names.iter().enumerate() {
                    self.out.push_str(if i == 0 { " " } else { ", " });
                    self.out.push_str(local);
                    if local != exported {
                        self.out.push_str(" as ");
                        self.module_export_name(exported);
                    }
                }
                self.out.push_str(if names.is_empty() { "}" } else { " }" });
                if let Some(m) = from {
                    self.out.push_str(" from ");
                    self.module_source(m);
                }
                self.out.push(';');
            }
            Stmt::ExportAll(ns, m) => {
                self.out.push_str("export *");
                if let Some(ns) = ns {
                    self.out.push_str(" as ");
                    self.module_export_name(ns);
                }
                self.out.push_str(" from ");
                self.module_source(m);
                self.out.push(';');
            }
            Stmt::ExportDefault(e) => {
                self.out.push_str("export default ");
                if starts_with_brace_or_function(e) && !matches!(e, Expr::Func(_) | Expr::Class(_)) {
                    self.out.push('(');
                    self.expr(e, P_ASSIGN);
                    self.out.push(')');
                } else {
                    self.expr(e, P_ASSIGN);
                }
                // `export default class {}` / `function () {}` are declarations
                let decl = matches!(e, Expr::Class(_)) || matches!(e, Expr::Func(f) if f.style != FuncStyle::Arrow);
                if !decl {
                    self.out.push(';');
                }
            }
            Stmt::Comment(c) => {
                self.out.push_str("/* ");
                self.out.push_str(&c.replace("*/", "* /"));
                self.out.push_str(" */");
            }
        }
    }

    fn module_export_name(&mut self, n: &str) {
        if is_identifier_name(n) {
            self.out.push_str(n);
        } else {
            self.out.push_str(&quote_js(&JsString::from_str(n)));
        }
    }

    fn module_source(&mut self, m: &ModuleSource) {
        self.out.push_str(&quote_js(&JsString::from_str(&m.name)));
        for (i, (key, value)) in m.attributes.iter().enumerate() {
            self.out.push_str(if i == 0 { " with { " } else { ", " });
            self.module_export_name(key);
            self.out.push_str(": ");
            self.out.push_str(&quote_js(value));
        }
        if !m.attributes.is_empty() {
            self.out.push_str(" }");
        }
    }

    fn import(&mut self, module: &ModuleSource, specs: &[ImportSpec]) {
        let mut default: Option<String> = None;
        let mut namespaces: Vec<String> = Vec::new();
        let mut named: Vec<String> = Vec::new();
        for s in specs {
            match &s.imported {
                None => namespaces.push(format!("* as {}", s.local)),
                Some(n) if n == "default" && default.is_none() => default = Some(s.local.clone()),
                Some(n) => {
                    let n2 = if is_identifier_name(n) { n.clone() } else { quote_js(&JsString::from_str(n)) };
                    if *n == s.local {
                        named.push(n2)
                    } else {
                        named.push(format!("{n2} as {}", s.local))
                    }
                }
            }
        }
        // A namespace import cannot be combined with named imports in one
        // declaration: emit as many declarations as needed.
        let mut decls: Vec<Vec<String>> = Vec::new();
        let named_clause = if named.is_empty() { None } else { Some(format!("{{ {} }}", named.join(", "))) };
        let mut first: Vec<String> = default.into_iter().collect();
        let mut ns = namespaces.into_iter();
        match ns.next() {
            Some(n) => {
                first.push(n);
                decls.push(first);
                for n in ns {
                    decls.push(vec![n]);
                }
                if let Some(c) = named_clause {
                    decls.push(vec![c]);
                }
            }
            None => {
                if let Some(c) = named_clause {
                    first.push(c);
                }
                decls.push(first);
            }
        }
        for (i, parts) in decls.iter().enumerate() {
            if i > 0 {
                self.nl();
            }
            self.out.push_str("import ");
            if !parts.is_empty() {
                self.out.push_str(&parts.join(", "));
                self.out.push_str(" from ");
            }
            self.module_source(module);
            self.out.push(';');
        }
    }

    fn for_binding(&mut self, b: &ForBinding) {
        if let Some(k) = b.decl {
            self.out.push_str(k.text());
            self.out.push(' ');
        }
        self.pattern(b.pat_ref());
    }

    pub fn pattern(&mut self, p: &Pattern) {
        match p {
            Pattern::Target(e) => self.expr(e, P_POSTFIX),
            Pattern::Array(elems, rest) => {
                self.out.push('[');
                for (i, el) in elems.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    if let Some(el) = el {
                        self.pat_elem(el);
                    }
                }
                if elems.last().is_some_and(|e| e.is_none()) && rest.is_none() {
                    self.out.push(',');
                }
                if let Some(r) = rest {
                    if !elems.is_empty() {
                        self.out.push_str(", ");
                    }
                    self.out.push_str("...");
                    self.pattern(r);
                }
                self.out.push(']');
            }
            Pattern::Object(props, rest) => {
                if props.is_empty() && rest.is_none() {
                    self.out.push_str("{}");
                    return;
                }
                self.out.push_str("{ ");
                for (i, (k, el)) in props.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    let shorthand = match (k, &el.pat) {
                        (PropKey::Name(n), Pattern::Target(t)) => matches!(&**t, Expr::Id(id) if n.eq_str(id)),
                        _ => false,
                    };
                    if !shorthand {
                        self.prop_key(k);
                        self.out.push_str(": ");
                    }
                    self.pat_elem(el);
                }
                if let Some(r) = rest {
                    if !props.is_empty() {
                        self.out.push_str(", ");
                    }
                    self.out.push_str("...");
                    self.pattern(r);
                }
                self.out.push_str(" }");
            }
        }
    }

    fn pat_elem(&mut self, el: &PatElem) {
        self.pattern(&el.pat);
        if let Some(d) = &el.default {
            self.out.push_str(" = ");
            self.expr(d, P_ASSIGN);
        }
    }

    pub fn prop_key(&mut self, k: &PropKey) {
        match k {
            PropKey::Name(n) => {
                let s = n.to_string_lossy();
                if n.is_well_formed() && (is_identifier_name(&s) || is_index_string(&s)) {
                    self.out.push_str(&s);
                } else {
                    self.out.push_str(&quote_js(n));
                }
            }
            PropKey::Computed(e) => {
                self.out.push('[');
                self.expr(e, P_ASSIGN);
                self.out.push(']');
            }
            PropKey::Private(n) => {
                self.out.push('#');
                self.out.push_str(n);
            }
        }
    }

    fn params(&mut self, params: &[Param]) {
        self.out.push('(');
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            if p.rest {
                self.out.push_str("...");
            }
            self.pattern(&p.pat);
            if let Some(d) = &p.default {
                self.out.push_str(" = ");
                self.expr(d, P_ASSIGN);
            }
        }
        self.out.push(')');
    }

    fn func_body(&mut self, body: &[Stmt]) {
        self.block(body);
    }

    pub fn function(&mut self, f: &FuncDef, _decl: bool) {
        match f.style {
            FuncStyle::Arrow => {
                if f.is_async {
                    self.out.push_str("async ");
                }
                let simple = f.params.len() == 1
                    && !f.params[0].rest
                    && f.params[0].default.is_none()
                    && matches!(&f.params[0].pat, Pattern::Target(t) if matches!(**t, Expr::Id(_)));
                if simple {
                    self.pattern(&f.params[0].pat);
                } else {
                    self.params(&f.params);
                }
                self.out.push_str(" => ");
                if let [Stmt::Return(Some(e))] = f.body.as_slice() {
                    if starts_with_brace_or_function(e) && matches!(leftmost(e), Expr::Object(_) | Expr::Assign(..))
                        || matches!(e, Expr::Seq(_))
                    {
                        self.out.push('(');
                        self.expr(e, P_SEQ);
                        self.out.push(')');
                    } else {
                        self.expr(e, P_ASSIGN);
                    }
                } else {
                    self.func_body(&f.body);
                }
            }
            FuncStyle::Normal => {
                if f.is_async {
                    self.out.push_str("async ");
                }
                self.out.push_str("function");
                if f.is_generator {
                    self.out.push('*');
                }
                if let Some(n) = &f.name {
                    self.out.push(' ');
                    self.out.push_str(n);
                } else if f.is_generator {
                    self.out.push(' ');
                }
                self.params(&f.params);
                self.out.push(' ');
                self.func_body(&f.body);
            }
            FuncStyle::Method | FuncStyle::Getter | FuncStyle::Setter | FuncStyle::ClassConstructor => {
                // Methods inside an object literal or class are printed by
                // their owner; here one stands alone (its class is gone, as
                // in a function recovered from memory).  Keep it valid:
                // `super` needs a class or an object literal around it.
                let start = self.out.len();
                self.params(&f.params);
                self.out.push(' ');
                self.func_body(&f.body);
                let text = self.out.split_off(start);
                let star = if f.is_generator { "*" } else { "" };
                let asy = if f.is_async { "async " } else { "" };
                if f.style == FuncStyle::ClassConstructor {
                    let ext = if text.contains("super(") { " extends Object" } else { "" };
                    let _ = write!(self.out, "class{ext} {{ constructor{text} }}");
                } else if !(text.contains("super.") || text.contains("super[")) {
                    let _ = write!(self.out, "{asy}function{star}{text}");
                } else {
                    match f.style {
                        FuncStyle::Getter => {
                            let _ = write!(self.out, "Object.getOwnPropertyDescriptor({{ get m{text} }}, \"m\").get");
                        }
                        FuncStyle::Setter => {
                            let _ = write!(self.out, "Object.getOwnPropertyDescriptor({{ set m{text} }}, \"m\").set");
                        }
                        _ => {
                            let _ = write!(self.out, "({{ {asy}{star}m{text} }}).m");
                        }
                    }
                }
            }
        }
    }

    fn method(&mut self, key: &PropKey, kind: MethodKind, f: &FuncDef) {
        match kind {
            MethodKind::Get => self.out.push_str("get "),
            MethodKind::Set => self.out.push_str("set "),
            MethodKind::Method => {
                if f.is_async {
                    self.out.push_str("async ");
                }
                if f.is_generator {
                    self.out.push('*');
                }
            }
        }
        match key {
            // (QuickJS does not read `static() {}`)
            PropKey::Name(n) if n.eq_str("static") => self.out.push_str("\"static\""),
            k => self.prop_key(k),
        }
        self.params(&f.params);
        self.out.push(' ');
        self.func_body(&f.body);
    }

    pub fn class(&mut self, c: &ClassDef) {
        self.out.push_str("class");
        if let Some(n) = &c.name {
            self.out.push(' ');
            self.out.push_str(n);
        }
        if let Some(e) = &c.extends {
            self.out.push_str(" extends ");
            self.expr(e, P_CALL);
        }
        self.out.push_str(" {");
        if c.constructor.is_none() && c.members.is_empty() {
            self.out.push('}');
            return;
        }
        self.level += 1;
        if let Some(ctor) = &c.constructor {
            self.nl();
            self.out.push_str("constructor");
            self.params(&ctor.params);
            self.out.push(' ');
            self.func_body(&ctor.body);
        }
        for m in &c.members {
            self.nl();
            if m.is_static {
                self.out.push_str("static ");
            }
            match &m.kind {
                ClassMemberKind::Method(kind, f) => self.method(&m.key, *kind, f),
                ClassMemberKind::Field(init) => {
                    match &m.key {
                        // `get;` would start a getter
                        PropKey::Name(n) if ["get", "set", "async", "static"].iter().any(|w| n.eq_str(w)) => {
                            self.out.push_str(&quote_js(n));
                        }
                        k => self.prop_key(k),
                    }
                    if let Some(e) = init {
                        self.out.push_str(" = ");
                        self.expr(e, P_ASSIGN);
                    }
                    self.out.push(';');
                }
                ClassMemberKind::StaticBlock(body) => {
                    if !m.is_static {
                        self.out.push_str("static ");
                    }
                    self.func_body(body);
                }
            }
        }
        self.level -= 1;
        self.nl();
        self.out.push('}');
    }

    fn object(&mut self, props: &[Prop]) {
        if props.is_empty() {
            self.out.push_str("{}");
            return;
        }
        let multiline = props.len() > 4 || props.iter().any(|p| matches!(p, Prop::Method(..)));
        self.out.push('{');
        if multiline {
            self.level += 1;
        }
        for (i, p) in props.iter().enumerate() {
            if multiline {
                self.nl();
            } else {
                self.out.push(' ');
            }
            match p {
                Prop::KeyValue(k, v) => {
                    self.prop_key(k);
                    self.out.push_str(": ");
                    self.expr(v, P_ASSIGN);
                }
                Prop::Shorthand(n) => self.out.push_str(n),
                Prop::Method(k, kind, f) => self.method(k, *kind, f),
                Prop::Spread(e) => {
                    self.out.push_str("...");
                    self.expr(e, P_ASSIGN);
                }
                Prop::Proto(e) => {
                    self.out.push_str("__proto__: ");
                    self.expr(e, P_ASSIGN);
                }
            }
            if i + 1 < props.len() {
                self.out.push(',');
            }
        }
        if multiline {
            self.level -= 1;
            self.nl();
            self.out.push('}');
        } else {
            self.out.push_str(" }");
        }
    }

    fn args(&mut self, args: &[Expr]) {
        self.out.push('(');
        for (i, a) in args.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.expr(a, P_ASSIGN);
        }
        self.out.push(')');
    }

    fn expr_noin(&mut self, e: &Expr, min: u8, no_in: bool) {
        if no_in && contains_in(e) {
            self.out.push('(');
            self.expr(e, P_SEQ);
            self.out.push(')');
        } else {
            self.expr(e, min);
        }
    }

    /// Print an object/callee position of a member or call expression.
    fn base(&mut self, obj: &Expr) {
        let wrap = match obj {
            Expr::OptChain(_) => true,
            Expr::Num(n) => !js_number(*n).contains(['.', 'e', 'N', 'I']) || prec(obj) < P_CALL,
            Expr::Func(_) | Expr::Class(_) => false,
            _ => prec(obj) < P_CALL,
        };
        if wrap {
            self.out.push('(');
            self.expr(obj, P_SEQ);
            self.out.push(')');
        } else {
            self.expr(obj, P_CALL);
        }
    }

    pub fn expr(&mut self, e: &Expr, min: u8) {
        if prec(e) < min {
            self.out.push('(');
            self.expr_inner(e);
            self.out.push(')');
        } else {
            self.expr_inner(e);
        }
    }

    fn expr_inner(&mut self, e: &Expr) {
        match e {
            Expr::Undefined => self.out.push_str("undefined"),
            Expr::Null => self.out.push_str("null"),
            Expr::Bool(b) => self.out.push_str(if *b { "true" } else { "false" }),
            Expr::Num(n) => {
                if *n == 0.0 && n.is_sign_negative() {
                    self.out.push_str("-0");
                } else {
                    self.out.push_str(&js_number(*n));
                }
            }
            Expr::BigInt(d) => {
                self.out.push_str(d);
                self.out.push('n');
            }
            Expr::Str(s) => self.out.push_str(&quote_js(s)),
            Expr::This => self.out.push_str("this"),
            Expr::Super => self.out.push_str("super"),
            Expr::NewTarget => self.out.push_str("new.target"),
            Expr::ImportMeta => self.out.push_str("import.meta"),
            Expr::Id(n) => self.out.push_str(n),
            Expr::Template(quasis, exprs) => {
                self.out.push('`');
                for (i, q) in quasis.iter().enumerate() {
                    self.out.push_str(&escape_js(q, Quote::Backtick));
                    if let Some(e) = exprs.get(i) {
                        self.out.push_str("${");
                        self.expr(e, P_ASSIGN);
                        self.out.push('}');
                    }
                }
                self.out.push('`');
            }
            Expr::Tagged(tag, raw, exprs) => {
                self.base(tag);
                self.out.push('`');
                for (i, q) in raw.iter().enumerate() {
                    self.out.push_str(&q.to_string_lossy());
                    if let Some(e) = exprs.get(i) {
                        self.out.push_str("${");
                        self.expr(e, P_SEQ);
                        self.out.push('}');
                    }
                }
                self.out.push('`');
            }
            Expr::Regex(src, flags) => {
                self.out.push('/');
                let s = src.to_string_lossy();
                self.out.push_str(if s.is_empty() { "(?:)" } else { &s });
                self.out.push('/');
                self.out.push_str(flags);
            }
            Expr::Array(items) => {
                self.out.push('[');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    if let Some(it) = it {
                        self.expr(it, P_ASSIGN);
                    }
                }
                if items.last().is_some_and(|e| e.is_none()) {
                    self.out.push(',');
                }
                self.out.push(']');
            }
            Expr::Object(props) => self.object(props),
            Expr::Spread(e) => {
                self.out.push_str("...");
                self.expr(e, P_ASSIGN);
            }
            Expr::Func(f) => self.function(f, false),
            Expr::Class(c) => self.class(c),
            Expr::Unary(op, a) => {
                self.out.push_str(op.text());
                let clash = match (op, &**a) {
                    (UnOp::Neg, Expr::Unary(UnOp::Neg, _)) | (UnOp::Plus, Expr::Unary(UnOp::Plus, _)) => true,
                    (UnOp::Neg, Expr::Update { inc: false, prefix: true, .. })
                    | (UnOp::Plus, Expr::Update { inc: true, prefix: true, .. }) => true,
                    (UnOp::Neg, Expr::Num(n)) => *n < 0.0 || n.is_sign_negative(),
                    (UnOp::Neg, Expr::BigInt(d)) => d.starts_with('-'),
                    _ => false,
                };
                if clash {
                    self.out.push('(');
                    self.expr(a, P_SEQ);
                    self.out.push(')');
                } else {
                    self.expr(a, P_UNARY);
                }
            }
            Expr::Update { inc, prefix, arg } => {
                let op = if *inc { "++" } else { "--" };
                if *prefix {
                    self.out.push_str(op);
                    self.expr(arg, P_POSTFIX);
                } else {
                    self.expr(arg, P_POSTFIX);
                    self.out.push_str(op);
                }
            }
            Expr::Bin(op, l, r) => {
                let p = op.prec();
                if *op == BinOp::Pow {
                    // The left operand of ** cannot be a unary expression.
                    self.expr(l, P_POSTFIX);
                    let _ = write!(self.out, " ** ");
                    self.expr(r, p);
                } else {
                    self.expr(l, p);
                    let _ = write!(self.out, " {} ", op.text());
                    self.expr(r, p + 1);
                }
            }
            Expr::Logical(op, l, r) => {
                let p = op.prec();
                let mix = |x: &Expr| match x {
                    Expr::Logical(o, ..) => (*op == LogOp::Nullish) != (*o == LogOp::Nullish),
                    _ => false,
                };
                if mix(l) {
                    self.out.push('(');
                    self.expr(l, P_SEQ);
                    self.out.push(')');
                } else {
                    self.expr(l, p);
                }
                let _ = write!(self.out, " {} ", op.text());
                if mix(r) {
                    self.out.push('(');
                    self.expr(r, P_SEQ);
                    self.out.push(')');
                } else if matches!(&**r, Expr::Logical(o, ..) if o == op) {
                    // `a && (b && c)` has the value of `a && b && c`
                    self.expr(r, p);
                } else {
                    self.expr(r, p + 1);
                }
            }
            Expr::Assign(op, target, value) => {
                match &**target {
                    Pattern::Target(t) => self.expr(t, P_POSTFIX),
                    p => self.pattern(p),
                }
                // "define" marks a class field definition (printed as `=`)
                let op = if *op == "define" { "" } else { op };
                let _ = write!(self.out, " {op}= ");
                self.expr(value, P_ASSIGN);
            }
            Expr::Cond(c, a, b) => {
                self.expr(c, P_COND + 1);
                self.out.push_str(" ? ");
                self.expr(a, P_ASSIGN);
                self.out.push_str(" : ");
                self.expr(b, P_ASSIGN);
            }
            Expr::Call { callee, args, optional } => {
                self.base(callee);
                if *optional {
                    self.out.push_str("?.");
                }
                self.args(args);
            }
            Expr::New(callee, args) => {
                self.out.push_str("new ");
                if is_call_chain(callee)
                    || has_optional(callee)
                    || prec(callee) < P_CALL
                    || matches!(**callee, Expr::OptChain(_))
                {
                    self.out.push('(');
                    self.expr(callee, P_SEQ);
                    self.out.push(')');
                } else {
                    self.expr(callee, P_NEW_NOARGS);
                }
                self.args(args);
            }
            Expr::SuperCall(args) => {
                self.out.push_str("super");
                self.args(args);
            }
            Expr::Member { obj, name, optional } => {
                self.base(obj);
                self.out.push_str(if *optional { "?." } else { "." });
                self.out.push_str(&name.to_string_lossy());
            }
            Expr::Index { obj, index, optional } => {
                self.base(obj);
                if *optional {
                    self.out.push_str("?.");
                }
                self.out.push('[');
                self.expr(index, P_SEQ);
                self.out.push(']');
            }
            Expr::Private { obj, name, optional } => {
                self.base(obj);
                self.out.push_str(if *optional { "?.#" } else { ".#" });
                self.out.push_str(name);
            }
            Expr::PrivateIn(name, obj) => {
                let _ = write!(self.out, "#{name} in ");
                self.expr(obj, 12);
            }
            Expr::Seq(v) => {
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.expr(x, P_ASSIGN);
                }
            }
            Expr::Yield(arg, delegate) => {
                self.out.push_str(if *delegate { "yield*" } else { "yield" });
                if let Some(a) = arg {
                    self.out.push(' ');
                    self.expr(a, P_ASSIGN);
                }
            }
            Expr::Await(a) => {
                self.out.push_str("await ");
                self.expr(a, P_UNARY);
            }
            Expr::DynImport(a) => {
                self.out.push_str("import(");
                self.expr(a, P_ASSIGN);
                self.out.push(')');
            }
            Expr::OptChain(e) => self.expr_inner(e),
            Expr::Raw(s) => self.out.push_str(s),
            Expr::Internal(k) => {
                let _ = write!(self.out, "/* internal {k} */ undefined");
            }
        }
    }
}

fn contains_in(e: &Expr) -> bool {
    match e {
        Expr::Bin(BinOp::In, ..) => true,
        Expr::Bin(_, l, r) | Expr::Logical(_, l, r) => contains_in(l) || contains_in(r),
        Expr::Cond(c, a, b) => contains_in(c) || contains_in(a) || contains_in(b),
        Expr::Assign(_, _, v) => contains_in(v),
        Expr::Seq(v) => v.iter().any(contains_in),
        Expr::Unary(_, a) => contains_in(a),
        _ => false,
    }
}

impl ForBinding {
    pub fn pat_ref(&self) -> &Pattern {
        &self.pat
    }
}

/// Print a list of statements as source text.
pub fn print_program(body: &[Stmt]) -> String {
    let mut p = Printer::new();
    p.program(body);
    p.out
}

pub fn print_expr(e: &Expr) -> String {
    let mut p = Printer::new();
    p.expr(e, P_SEQ);
    p.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(v: f64) -> Box<Expr> {
        Box::new(Expr::Num(v))
    }
    fn id(s: &str) -> Box<Expr> {
        Box::new(Expr::id(s))
    }

    #[test]
    fn precedence() {
        let e = Expr::Bin(BinOp::Mul, Box::new(Expr::Bin(BinOp::Add, id("a"), id("b"))), id("c"));
        assert_eq!(print_expr(&e), "(a + b) * c");
        let e = Expr::Bin(BinOp::Sub, id("a"), Box::new(Expr::Bin(BinOp::Sub, id("b"), id("c"))));
        assert_eq!(print_expr(&e), "a - (b - c)");
        let e = Expr::Bin(BinOp::Pow, id("a"), Box::new(Expr::Bin(BinOp::Pow, id("b"), n(2.0))));
        assert_eq!(print_expr(&e), "a ** b ** 2");
        let e = Expr::Bin(BinOp::Pow, Box::new(Expr::Unary(UnOp::Neg, id("a"))), n(2.0));
        assert_eq!(print_expr(&e), "(-a) ** 2");
        let e = Expr::Unary(UnOp::Neg, Box::new(Expr::Unary(UnOp::Neg, id("a"))));
        assert_eq!(print_expr(&e), "-(-a)");
    }

    #[test]
    fn statement_starting_with_object() {
        let s = Stmt::Expr(Expr::Member {
            obj: Box::new(Expr::Object(vec![])),
            name: JsString::from_str("x"),
            optional: false,
        });
        assert_eq!(print_program(&[s]), "({}.x);\n");
    }

    #[test]
    fn optional_chain_sealing() {
        let chain = Expr::Member { obj: id("a"), name: JsString::from_str("b"), optional: true };
        let e = Expr::Member {
            obj: Box::new(Expr::OptChain(Box::new(chain))),
            name: JsString::from_str("c"),
            optional: false,
        };
        assert_eq!(print_expr(&e), "(a?.b).c");
    }

    #[test]
    fn nullish_mixing() {
        let e = Expr::Logical(LogOp::Nullish, Box::new(Expr::Logical(LogOp::Or, id("a"), id("b"))), id("c"));
        assert_eq!(print_expr(&e), "(a || b) ?? c");
    }
}
