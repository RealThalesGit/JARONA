//! Semantics of the individual instructions.

use std::rc::Rc;

use super::ast::*;
use super::engine::*;
use crate::bytecode::insn::VAR_GLOBAL_FUNCTION_DECL;
use crate::bytecode::opcodes::{Era, Op};
use crate::bytecode::value::{ClosureVar, CLOSURE_MODULE_DECL};
use crate::bytecode::JsString;

/// What the region driver should do after an instruction.
pub enum Flow {
    Next,
    Goto(usize),
    /// Control does not fall through (return, throw, break, ...).
    Stop,
}

fn binop(op: Op) -> Option<BinOp> {
    Some(match op {
        Op::Add => BinOp::Add,
        Op::Sub => BinOp::Sub,
        Op::Mul => BinOp::Mul,
        Op::Div => BinOp::Div,
        Op::Mod => BinOp::Mod,
        Op::Pow => BinOp::Pow,
        Op::Shl => BinOp::Shl,
        Op::Sar => BinOp::Sar,
        Op::Shr => BinOp::Shr,
        Op::Lt => BinOp::Lt,
        Op::Lte => BinOp::Lte,
        Op::Gt => BinOp::Gt,
        Op::Gte => BinOp::Gte,
        Op::Instanceof => BinOp::Instanceof,
        Op::In => BinOp::In,
        Op::Eq => BinOp::Eq,
        Op::Neq => BinOp::Neq,
        Op::StrictEq => BinOp::StrictEq,
        Op::StrictNeq => BinOp::StrictNeq,
        Op::And => BinOp::BitAnd,
        Op::Xor => BinOp::BitXor,
        Op::Or => BinOp::BitOr,
        _ => return None,
    })
}

/// Turn `"a".concat(x, "b", ...)` (how QuickJS compiles template
/// literals) back into a template.
fn concat_to_template(callee: &Expr, args: &[Expr]) -> Option<Expr> {
    let Expr::Member { obj, name, optional: false } = callee else { return None };
    if !name.eq_str("concat") {
        return None;
    }
    let Expr::Str(first) = &**obj else { return None };
    let mut quasis = vec![first.clone()];
    let mut exprs = Vec::new();
    let mut last_was_str = true;
    for a in args {
        match a {
            Expr::Str(s) if !last_was_str => {
                *quasis.last_mut().unwrap() = s.clone();
                last_was_str = true;
            }
            Expr::Spread(_) => return None,
            e => {
                if !last_was_str {
                    quasis.push(JsString::default());
                }
                exprs.push(e.clone());
                quasis.push(JsString::default());
                last_was_str = false;
            }
        }
    }
    if exprs.is_empty() {
        return None;
    }
    Some(Expr::Template(quasis, exprs))
}

impl<'a> Eng<'a> {
    fn local(&self, idx: i32) -> Var {
        Var::Local(self.arg_count() + idx as usize)
    }

    fn rd(&mut self, v: Var, st: &mut Stack) {
        let e = self.read_var(&v);
        self.push(st, e);
    }

    /// Pop a value and materialise it as an expression.
    pub fn popx(&mut self, st: &mut Stack) -> Expr {
        let v = self.pop(st);
        // the value is now part of an expression: other copies of it
        // (made by `dup`) need not be evaluated again when dropped
        if st.iter().any(|x| x.id == v.id) {
            self.consumed.insert(v.id);
        }
        self.val(v)
    }

    /// Pop `n` values (bottom first).
    fn popn(&mut self, st: &mut Stack, n: usize) -> Vec<Expr> {
        // damaged code asks for up to 65535 values that are not there
        let n = n.min(st.len() + 16);
        let mut v: Vec<Expr> = (0..n).map(|_| self.popx(st)).collect();
        v.reverse();
        v
    }

    /// Arguments built as an array literal by spread calls.
    fn array_to_args(&mut self, e: Expr) -> Vec<Expr> {
        match e {
            Expr::Array(items) => items.into_iter().map(|x| x.unwrap_or(Expr::Undefined)).collect(),
            other => vec![Expr::Spread(Box::new(other))],
        }
    }

    fn make_call(&mut self, callee: Expr, args: Vec<Expr>) -> Expr {
        if let Some(t) = concat_to_template(&callee, &args) {
            return t;
        }
        // Tagged template: first argument is the template object.
        if let Some(Expr::Tagged(_, raw, _)) = args.first() {
            let raw = raw.clone();
            let exprs: Vec<Expr> = args[1..].to_vec();
            if exprs.len() + 1 == raw.len() {
                return Expr::Tagged(Box::new(callee), raw, exprs);
            }
        }
        Expr::Call { callee: Box::new(callee), args, optional: false }
    }

    /// Is what comes before instruction `i` a read that throws when the
    /// variable does not exist, or not yet (or `typeof` that)?
    fn may_throw(&self, i: usize) -> bool {
        let before = |k: usize| i.checked_sub(k).and_then(|k| self.op_at(k));
        match before(1) {
            Some(Op::GetVar | Op::GetLocCheck | Op::GetVarRefCheck) => true,
            Some(Op::Typeof) => matches!(before(2), Some(Op::GetLocCheck | Op::GetVarRefCheck)),
            _ => false,
        }
    }

    /// The parameter that `...` puts in a pattern.
    pub fn rest_name(&self, arg: usize) -> String {
        format!("_arg{arg}")
    }

    /// `function f({}) {}` checks its argument, and leaves it on the stack; so
    /// does a class that nothing uses.
    fn finish_patterns(&mut self, st: &mut Stack, out: &mut Vec<Stmt>) {
        while let Some(k) = st.iter().rposition(|v| matches!(self.mk_of(&v.e), Some(Mk::PatSrc(_) | Mk::ClassCtor(_))))
        {
            let v = st.remove(k);
            self.drop_value(v, st, out);
        }
    }

    /// `.name` of a function (atom 0: it has none).
    pub fn func_name(&self, atom: u32) -> String {
        if atom == 0 {
            String::new()
        } else {
            self.prog.atoms.text(atom)
        }
    }

    /// Does a call with `args` arguments run the getter (`false`) or the
    /// setter of a private name?
    fn accessor(&self, args: i32, st: &Stack) -> Option<(Expr, bool)> {
        let f = st.len().checked_sub(1 + args as usize)?;
        match self.mk_of(&st[f].e)? {
            Mk::Accessor(e, set) if i32::from(*set) == args && f > 0 => Some(((**e).clone(), *set)),
            _ => None,
        }
    }

    fn method_call(&mut self, this: SVal, func: SVal, args: Vec<Expr>) -> Expr {
        let fe = self.materialize(func.e);
        let this_e = self.materialize(this.e);
        let base_matches = match &fe {
            Expr::Member { obj, .. } | Expr::Index { obj, .. } | Expr::Private { obj, .. } => {
                **obj == this_e || matches!(**obj, Expr::Super) && this_e == Expr::This
            }
            Expr::OptChain(_) => true,
            _ => false,
        };
        if base_matches {
            self.make_call(fe, args)
        } else if matches!(this_e, Expr::Undefined) {
            self.plain_call(fe, args)
        } else {
            let mut a = vec![this_e];
            a.extend(args);
            Expr::Call { callee: Box::new(member(fe, JsString::from_str("call"))), args: a, optional: false }
        }
    }

    /// Call with `this` = undefined.
    fn plain_call(&mut self, callee: Expr, args: Vec<Expr>) -> Expr {
        let callee = match callee {
            e @ (Expr::Member { .. } | Expr::Index { .. } | Expr::Private { .. }) => Expr::Seq(vec![Expr::Num(0.0), e]),
            // a direct `eval` has an instruction of its own: this one runs
            // its argument in the global scope
            Expr::Id(n) if n == "eval" => Expr::Seq(vec![Expr::Num(0.0), Expr::Id(n)]),
            e => e,
        };
        self.make_call(callee, args)
    }

    // ------------------------------------------------------------ step --

    pub fn step(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Flow {
        self.read[i] = true;
        let ins = self.code.insns[i].clone();
        use Op::*;
        match ins.op {
            SetHomeObject => {
                // remember whether a method closure belongs to the class
                // (static) or to its prototype
                let n = st.len();
                if n >= 2 {
                    if let Some(c) = match self.mk_of(&st[n - 2].e) {
                        Some(Mk::ClassCtor(c)) => Some((*c, true)),
                        Some(Mk::ClassProto(c)) => Some((*c, false)),
                        _ => None,
                    } {
                        let id = st[n - 1].id;
                        self.home_of.insert(id, c);
                    }
                }
            }
            CheckBrand => {
                // obj func -> obj func: `obj.#method`
                let n = st.len();
                if n >= 2 {
                    if let Expr::Id(name) = &st[n - 1].e {
                        if let Some(p) = name.strip_prefix('#') {
                            let obj = self.materialize(st[n - 2].e.clone());
                            let e = Expr::Private { obj: Box::new(obj), name: bare(p).to_string(), optional: false };
                            st[n - 1].e = match p.split_once('<') {
                                Some((_, kind)) => self.mk(Mk::Accessor(Box::new(e), kind == "set>")),
                                None => e,
                            };
                        }
                    }
                }
            }
            Invalid | Nop | SetLocUninitialized | CloseLoc | InitialYield | CheckCtor | ToPropkey | ToPropkey2
            | IteratorCheckObject => {}
            SetName | SetNameComputed => {
                let name = (ins.op == SetName).then(|| self.func_name(ins.atom));
                let f = st.last_mut();
                if let Some(SVal { e: Expr::Func(d), .. }) = f {
                    d.called = name;
                }
            }
            PushI32 => self.push(st, Expr::Num(ins.arg as f64)),
            PushBigintI32 => {
                let e = if ins.arg < 0 {
                    Expr::Unary(UnOp::Neg, Box::new(Expr::BigInt((ins.arg as i64).abs().to_string())))
                } else {
                    Expr::BigInt(ins.arg.to_string())
                };
                self.push(st, e)
            }
            PushConst => {
                let k = ins.arg as usize;
                let e = match self.f.cpool.get(k) {
                    Some(crate::bytecode::value::Value::Function(func)) => {
                        let role = if super::func::is_ctor_push(self, i) {
                            Role::ClassCtor { derived: func.flags.is_derived_class_constructor }
                        } else {
                            Role::Nested
                        };
                        self.closure_expr(k, role)
                    }
                    _ => self.cpool_expr(k),
                };
                self.push(st, e)
            }
            Fclosure => {
                let e = self.closure_expr(ins.arg as usize, Role::Nested);
                self.push(st, e)
            }
            PushAtomValue => {
                let s = self.atom_js(ins.atom);
                self.push(st, Expr::Str(s))
            }
            PushEmptyString => self.push(st, Expr::Str(JsString::default())),
            PrivateSymbol => {
                let n = self.prog.atoms.text(ins.atom);
                self.push(st, Expr::Raw(n))
            }
            Undefined => self.push(st, Expr::Undefined),
            Null => self.push(st, Expr::Null),
            PushThis => self.push(st, Expr::This),
            PushFalse => self.push(st, Expr::Bool(false)),
            PushTrue => self.push(st, Expr::Bool(true)),
            Object => self.push(st, Expr::Object(Vec::new())),
            SpecialObject => {
                let e = match ins.arg {
                    0 | 1 => Expr::id("arguments"),
                    2 => self.mk(Mk::ActiveFunc),
                    3 => Expr::NewTarget,
                    4 => self.mk(Mk::HomeObject),
                    6 => Expr::ImportMeta,
                    _ => Expr::Raw("/* var object */ {}".into()),
                };
                self.push(st, e)
            }
            Rest => {
                // The rest argument may first be copied into a separate
                // parameter scope when an earlier argument has a default.
                if (ins.arg as usize) < self.arg_count() {
                    self.rd(Var::Local(ins.arg as usize), st)
                } else {
                    // `...[a, b]`: a parameter without a name
                    let name = self.rest_name(ins.arg as usize);
                    self.push(st, Expr::Id(name))
                }
            }
            Drop => {
                let v = self.pop(st);
                // Keep an explicitly discarded function expression. A
                // later drop of a duplicate used by a store must stay silent.
                if i > 0
                    && self.op_at(i - 1) == Some(Fclosure)
                    && self.pool_uses.get(self.code.insns[i - 1].arg as usize) == Some(&1)
                    && matches!(v.e, Expr::Func(_))
                    && !self.consumed.contains(&v.id)
                    && !sval_ids_contains(st, v.id)
                {
                    out.push(Stmt::Expr(v.e));
                } else if self.may_throw(i) && is_read(&v.e) {
                    // `try { ObjC; } catch (e) { ... }`: throws if missing
                    self.inside |= self.has_own_values(v.id, st);
                    out.push(Stmt::Expr(v.e));
                } else {
                    self.drop_value(v, st, out);
                }
            }
            Nip => {
                let a = self.pop(st);
                let b = self.pop(st);
                self.drop_value(b, st, out);
                st.push(a);
            }
            Nip1 => {
                let c = self.pop(st);
                let b = self.pop(st);
                let a = self.pop(st);
                self.drop_value(a, st, out);
                st.push(b);
                st.push(c);
            }
            Dup => {
                let v = self.pop(st);
                st.push(v.clone());
                st.push(v);
            }
            Dup1 => {
                let b = self.pop(st);
                let a = self.pop(st);
                st.push(a.clone());
                st.push(a);
                st.push(b);
            }
            Dup2 => {
                let b = self.pop(st);
                let a = self.pop(st);
                st.extend([a.clone(), b.clone(), a, b]);
            }
            Dup3 => {
                let c = self.pop(st);
                let b = self.pop(st);
                let a = self.pop(st);
                st.extend([a.clone(), b.clone(), c.clone(), a, b, c]);
            }
            Insert2 => {
                let a = self.pop(st);
                let o = self.pop(st);
                st.extend([a.clone(), o, a]);
            }
            Insert3 => {
                let a = self.pop(st);
                let p = self.pop(st);
                let o = self.pop(st);
                st.extend([a.clone(), o, p, a]);
            }
            Insert4 => {
                let a = self.pop(st);
                let p = self.pop(st);
                let o = self.pop(st);
                let t = self.pop(st);
                st.extend([a.clone(), t, o, p, a]);
            }
            Perm3 => {
                let b = self.pop(st);
                let a = self.pop(st);
                let o = self.pop(st);
                st.extend([a, o, b]);
            }
            Perm4 => {
                let b = self.pop(st);
                let a = self.pop(st);
                let p = self.pop(st);
                let o = self.pop(st);
                st.extend([a, o, p, b]);
            }
            Perm5 => {
                let b = self.pop(st);
                let a = self.pop(st);
                let p = self.pop(st);
                let o = self.pop(st);
                let t = self.pop(st);
                st.extend([a, t, o, p, b]);
            }
            Swap => {
                let b = self.pop(st);
                let a = self.pop(st);
                st.extend([b, a]);
            }
            Swap2 => {
                let d = self.pop(st);
                let c = self.pop(st);
                let b = self.pop(st);
                let a = self.pop(st);
                st.extend([c, d, a, b]);
            }
            Rot3l => {
                let b = self.pop(st);
                let a = self.pop(st);
                let x = self.pop(st);
                st.extend([a, b, x]);
            }
            Rot3r => {
                let x = self.pop(st);
                let b = self.pop(st);
                let a = self.pop(st);
                st.extend([x, a, b]);
            }
            Rot4l => {
                let c = self.pop(st);
                let b = self.pop(st);
                let a = self.pop(st);
                let x = self.pop(st);
                st.extend([a, b, c, x]);
            }
            Rot5l => {
                let d = self.pop(st);
                let c = self.pop(st);
                let b = self.pop(st);
                let a = self.pop(st);
                let x = self.pop(st);
                st.extend([a, b, c, d, x]);
            }
            // QuickJS 2025: the implicit constructor of a derived class
            // (QuickJS 2024 compiled `super(...arguments)` instead)
            InitCtor => {
                let args = vec![Expr::Spread(Box::new(Expr::Id("arguments".into())))];
                self.push(st, Expr::SuperCall(args))
            }
            CallConstructor => {
                let args = self.popn(st, ins.arg as usize);
                let _nt = self.pop(st);
                let func = self.popx(st);
                // `super[super()]` reads `this` first, which throws
                if func == Expr::Super && self.pure_depth == 0 && st.iter().any(|v| v.e == Expr::This) {
                    out.push(Stmt::Expr(Expr::This));
                }
                let e = match func {
                    Expr::Super => Expr::SuperCall(args),
                    f => Expr::New(Box::new(f), args),
                };
                self.push(st, e)
            }
            Call | TailCall => {
                let args = self.popn(st, ins.arg as usize);
                let func = self.popx(st);
                let e = self.plain_call(func, args);
                if ins.op == TailCall {
                    return self.do_return(Some(e), out);
                }
                self.push(st, e)
            }
            CallMethod if matches!(self.accessor(ins.arg, st), Some((_, true))) => {
                let Some((target, _)) = self.accessor(ins.arg, st) else { unreachable!() };
                let v = self.pop(st);
                self.pop(st);
                self.pop(st);
                self.store_lhs(target, v, st, out);
                self.push(st, Expr::Undefined);
            }
            CallMethod | TailCallMethod if self.accessor(ins.arg, st).is_some() => {
                let Some((value, _)) = self.accessor(ins.arg, st) else { unreachable!() };
                self.pop(st);
                self.pop(st);
                if ins.op == TailCallMethod {
                    return self.do_return(Some(value), out);
                }
                self.push(st, value)
            }
            CallMethod | TailCallMethod => {
                let args = self.popn(st, ins.arg as usize);
                let func = self.pop(st);
                let this = self.pop(st);
                let e = self.method_call(this, func, args);
                if ins.op == TailCallMethod {
                    return self.do_return(Some(e), out);
                }
                self.push(st, e)
            }
            ArrayFrom => {
                let items = self.popn(st, ins.arg as usize);
                self.push(st, Expr::Array(items.into_iter().map(Some).collect()))
            }
            Apply => {
                let arr = self.popx(st);
                let this = self.pop(st);
                let func = self.pop(st);
                let args = self.array_to_args(arr);
                let e = if ins.arg == 1 {
                    match self.materialize(func.e) {
                        Expr::Super => Expr::SuperCall(args),
                        f => Expr::New(Box::new(f), args),
                    }
                } else {
                    self.method_call(this, func, args)
                };
                self.push(st, e)
            }
            Return => {
                let v = self.popx(st);
                self.flush_stack(st, out);
                return self.do_return(Some(v), out);
            }
            ReturnUndef => {
                self.flush_stack(st, out);
                return self.do_return(None, out);
            }
            ReturnAsync => {
                let v = self.popx(st);
                self.flush_stack(st, out);
                // (`return x` in an asynchronous generator waits for `x`)
                let v = match v {
                    Expr::Await(x) if self.f.flags.func_kind == 3 => *x,
                    v => v,
                };
                // (`return undefined` too, unlike `return`)
                let before = [i.wrapping_sub(2), i.wrapping_sub(1)].map(|k| self.op_at(k));
                let written = matches!(before, [Some(Undefined | GetVar), Some(Await)]);
                let v = if matches!(v, Expr::Undefined) && !written { None } else { Some(v) };
                return self.do_return(v, out);
            }
            CheckCtorReturn => {
                // `return x` in a derived constructor:
                //   check_ctor_return; if_false L; drop; <this>; L: return
                let v = self.pop(st);
                if self.is_ctor_return(i) {
                    let e = self.val(v);
                    return self.do_return(Some(e), out);
                }
                st.push(v);
                self.push(st, Expr::Bool(true));
            }
            Throw => {
                let v = self.popx(st);
                self.flush_stack(st, out);
                out.push(Stmt::Throw(v));
                return Flow::Stop;
            }
            // `delete super.x` throws
            ThrowError if ins.arg2 == 3 && st.len() >= 2 && matches!(st[st.len() - 2].e, Expr::Super) => {
                let key = self.popx(st);
                let obj = Box::new(self.popx(st));
                let e = match key {
                    Expr::Str(name) => Expr::Member { obj, name, optional: false },
                    key => Expr::Index { obj, index: Box::new(key), optional: false },
                };
                out.push(Stmt::Expr(Expr::Unary(UnOp::Delete, Box::new(e))));
                return Flow::Stop;
            }
            ThrowError => {
                let name = self.prog.atoms.text(ins.atom);
                let (cls, msg) = match ins.arg2 {
                    0 => ("TypeError", format!("'{name}' is read-only")),
                    1 => ("SyntaxError", format!("redeclaration of '{name}'")),
                    2 => ("ReferenceError", format!("{name} is not initialized")),
                    3 => ("ReferenceError", "unsupported reference to 'super'".to_string()),
                    _ => ("TypeError", "iterator does not have a throw method".to_string()),
                };
                out.push(Stmt::Throw(Expr::New(Box::new(Expr::id(cls)), vec![Expr::str(&msg)])));
                return Flow::Stop;
            }
            Eval => {
                let args = self.popn(st, ins.arg as usize);
                let _f = self.pop(st);
                self.push(st, Expr::Call { callee: Box::new(Expr::id("eval")), args, optional: false })
            }
            ApplyEval => {
                let arr = self.popx(st);
                let _f = self.pop(st);
                let args = self.array_to_args(arr);
                self.push(st, Expr::Call { callee: Box::new(Expr::id("eval")), args, optional: false })
            }
            Regexp => {
                let bc = self.popx(st);
                let pat = self.popx(st);
                let e = match (pat, bc) {
                    (Expr::Str(p), Expr::Str(b)) => {
                        Expr::Regex(p, regexp_flags(&b, self.f.dialect.era() >= Era::Q2025_09))
                    }
                    (p, b) => Expr::New(Box::new(Expr::id("RegExp")), vec![p, b]),
                };
                self.push(st, e)
            }
            GetSuper => {
                let v = self.popx(st);
                let e = match self.mk_of(&v) {
                    Some(Mk::ActiveFunc) => self.mk(Mk::SuperCtor),
                    _ => Expr::Super,
                };
                self.push(st, e)
            }
            Import => {
                let v = self.popx(st);
                self.push(st, Expr::DynImport(Box::new(v)))
            }
            // QuickJS 2025-09: `import(specifier, options)`
            ImportV2 => {
                let opts = self.popx(st);
                let v = self.popx(st);
                let e = if matches!(opts, Expr::Undefined) {
                    Expr::DynImport(Box::new(v))
                } else {
                    Expr::Call { callee: Box::new(Expr::Id("import".into())), args: vec![v, opts], optional: false }
                };
                self.push(st, e)
            }
            CheckVar => self.push(st, Expr::Bool(true)),
            GetVarUndef | GetVar => self.rd(Var::Global(ins.atom), st),
            PutVar | PutVarInit | PutVarStrict => {
                let v = self.pop(st);
                if ins.op == PutVarStrict {
                    // the `check_var` flag below the value
                    let flag = self.pop(st);
                    self.consumed.insert(flag.id);
                }
                self.store_var(Var::Global(ins.atom), ins.op == PutVarInit, v, false, st, out);
            }
            GetRefValue => {
                let prop = self.pop(st);
                let obj = self.pop(st);
                let e = match self.mk_of(&obj.e) {
                    Some(Mk::Ref(t)) => (**t).clone(),
                    _ => Expr::Raw("/* ref */ undefined".into()),
                };
                st.push(obj);
                st.push(prop);
                self.push(st, e)
            }
            PutRefValue => {
                let v = self.pop(st);
                let _prop = self.pop(st);
                let obj = self.pop(st);
                let target = match self.mk_of(&obj.e) {
                    Some(Mk::Ref(t)) => (**t).clone(),
                    _ => Expr::Raw("/* ref */ undefined".into()),
                };
                // `var { x: p } = o;` stores through a reference in sloppy code
                let local = match &target {
                    Expr::Id(n) if self.in_with.is_empty() => (self.arg_count()..self.declared.len())
                        .find(|&k| self.env.vardef_names[k] == *n)
                        .filter(|&k| !self.declared[k] && !self.f.vardefs[k].is_lexical),
                    _ => None,
                };
                let var = local.map(Var::Local);
                if var.is_none()
                    || !self.pattern_store(
                        Pattern::Target(Box::new(target.clone())),
                        var.as_ref().map(|v| (v, false)),
                        &v,
                    )
                {
                    self.store_lhs(target, v, st, out);
                }
            }
            DefineVar | CheckDefineVar => {
                if ins.op == DefineVar {
                    let name = self.global_name(ins.atom);
                    let flags = ins.arg2;
                    let kind = if flags & 128 != 0 {
                        Some(if flags & 2 != 0 { DeclKind::Let } else { DeclKind::Const })
                    } else {
                        Some(DeclKind::Var)
                    };
                    if !self.globals.iter().any(|(n, _)| *n == name) {
                        self.globals.push((name, kind));
                    }
                }
            }
            DefineFunc => {
                let v = self.popx(st);
                let name = self.global_name(ins.atom);
                self.globals.push((name.clone(), None));
                self.declared_globals.insert(name.clone());
                match v {
                    Expr::Func(mut f) if f.style == FuncStyle::Normal || f.style == FuncStyle::Arrow => {
                        f.style = FuncStyle::Normal;
                        f.name = Some(name);
                        out.push(Stmt::Func(f));
                    }
                    other => out.push(Stmt::Decl(
                        DeclKind::Var,
                        vec![(Pattern::Target(Box::new(Expr::Id(name))), Some(other))],
                    )),
                }
            }
            GetField | GetField2 | GetLength | GetArrayEl | GetArrayEl2 if self.pat_src_below(&ins, st).is_some() => {
                let p = self.pat_src_below(&ins, st).unwrap();
                let key = match ins.op {
                    GetField | GetField2 => self.atom_key(ins.atom),
                    GetLength => PropKey::Name(JsString::from_str("length")),
                    _ => {
                        let k = self.popx(st);
                        computed_key(k)
                    }
                };
                if matches!(ins.op, GetField | GetLength | GetArrayEl) {
                    let _ = self.pop(st);
                }
                let v = self.mk(Mk::PatValue(p, PatSlot::Key(key)));
                self.push(st, v)
            }
            GetField => {
                self.note_read(st, 1);
                let o = self.popx(st);
                let e = self.member_atom(o, ins.atom);
                self.push(st, e)
            }
            GetField2 => {
                let o = self.pop(st);
                // the object is evaluated inside the member expression; the
                // copy kept as `this` must not be evaluated again
                self.consumed.insert(o.id);
                let oe = self.materialize(o.e.clone());
                let e = self.member_atom(oe, ins.atom);
                self.places.insert(o.id);
                st.push(o);
                self.push(st, e)
            }
            GetLength => {
                self.note_read(st, 1);
                let o = self.popx(st);
                self.push(st, member(o, JsString::from_str("length")))
            }
            PutField => {
                let v = self.pop(st);
                // A sparse literal ends with a length write to a duplicate
                // of the array. Keep its elements (and side effects) once.
                if let [.., array, copy] = st.as_mut_slice() {
                    if array.id == copy.id && self.prog.atoms.text(ins.atom) == "length" {
                        if let Expr::Array(items) = &mut array.e {
                            let length = match v.e {
                                Expr::Num(n) if n.fract() == 0.0 => Some(n as usize),
                                _ if matches!(self.mk_of(&v.e), Some(Mk::ArrIdx)) => Some(items.len()),
                                _ => None,
                            };
                            if let Some(n) = length.filter(|&n| (items.len()..items.len() + 10_000).contains(&n)) {
                                items.resize(n, None);
                                st.pop();
                                return Flow::Next;
                            }
                        }
                    }
                }
                self.updates = self.was_read(st, 1);
                let o = self.popx(st);
                let t = self.member_atom(o, ins.atom);
                self.store_lhs(t, v, st, out);
            }
            GetPrivateField => {
                let name = self.popx(st);
                self.note_read(st, 1);
                let o = self.popx(st);
                let e = Expr::Private { obj: Box::new(o), name: private_name(&name), optional: false };
                self.push(st, e)
            }
            PutPrivateField => {
                let name = self.popx(st);
                let v = self.pop(st);
                self.updates = self.was_read(st, 1);
                let o = self.popx(st);
                let t = Expr::Private { obj: Box::new(o), name: private_name(&name), optional: false };
                self.store_lhs(t, v, st, out);
            }
            DefinePrivateField => {
                let v = self.popx(st);
                let name = self.popx(st);
                let o = self.pop(st);
                self.define_field(o, PropKey::Private(private_name(&name)), v, st, out);
            }
            PrivateIn => {
                let name = self.popx(st);
                let o = self.popx(st);
                self.push(st, Expr::PrivateIn(private_name(&name), Box::new(o)))
            }
            GetArrayEl => {
                self.note_read(st, 2);
                let p = self.popx(st);
                let o = self.popx(st);
                let e = index_expr(o, p);
                self.push(st, e)
            }
            // QuickJS 2025-09: `to_propkey2; dup2; get_array_el` in one
            GetArrayEl3 => {
                let p = self.pop(st);
                let o = self.pop(st);
                st.extend([o.clone(), p.clone(), o, p]);
                self.note_read(st, 2);
                let p = self.popx(st);
                let o = self.popx(st);
                let e = index_expr(o, p);
                self.push(st, e)
            }
            GetArrayEl2 => {
                let p = self.popx(st);
                let o = self.pop(st);
                self.consumed.insert(o.id);
                let oe = self.materialize(o.e.clone());
                let e = index_expr(oe, p);
                st.push(o);
                self.push(st, e)
            }
            PutArrayEl => {
                let v = self.pop(st);
                self.updates = self.was_read(st, 2);
                let p = self.popx(st);
                let o = self.popx(st);
                let t = index_expr(o, p);
                self.store_lhs(t, v, st, out);
            }
            GetSuperValue => {
                self.note_read(st, 1);
                let p = self.popx(st);
                let _o = self.pop(st);
                let _this = self.pop(st);
                self.push(st, index_expr(Expr::Super, p))
            }
            PutSuperValue => {
                let v = self.pop(st);
                self.updates = self.was_read(st, 1);
                let p = self.popx(st);
                let _o = self.pop(st);
                let _this = self.pop(st);
                self.store_lhs(index_expr(Expr::Super, p), v, st, out);
            }
            DefineField => {
                let v = self.popx(st);
                let o = self.pop(st);
                let key = self.atom_key(ins.atom);
                self.define_field(o, key, v, st, out);
            }
            SetProto => {
                let p = self.popx(st);
                let mut o = self.pop(st);
                if let Expr::Object(props) = &mut o.e {
                    props.push(Prop::Proto(p));
                }
                st.push(o);
            }
            DefineArrayEl => {
                let v = self.popx(st);
                let idx = self.pop(st);
                let mut a = self.pop(st);
                match &mut a.e {
                    Expr::Array(items) => items.push(Some(v)),
                    Expr::Object(props) => {
                        let k = self.materialize(idx.e.clone());
                        self.consumed.insert(idx.id);
                        props.push(Prop::KeyValue(computed_key(k), v));
                    }
                    Expr::This => {
                        // Computed class fields use define_array_el and
                        // retain both the receiver and the key.
                        let key = self.materialize(idx.e.clone());
                        self.consumed.insert(idx.id);
                        self.define_field(a, PropKey::Computed(Box::new(key)), v, st, out);
                        st.push(idx);
                        return Flow::Next;
                    }
                    _ => {}
                }
                st.push(a);
                st.push(idx);
            }
            Append => {
                let it = self.popx(st);
                let idx = self.pop(st);
                let mut a = self.pop(st);
                if let Expr::Array(items) = &mut a.e {
                    // The first spread carries the initial fixed index,
                    // including elisions before the iterable.
                    if let Expr::Num(n) = idx.e {
                        let k = n as usize;
                        if k > items.len() && k < items.len() + 10_000 {
                            items.resize(k, None);
                        }
                    }
                    items.push(Some(Expr::Spread(Box::new(it))));
                }
                st.push(a);
                let m = self.mk(Mk::ArrIdx);
                self.push(st, m);
            }
            CopyDataProperties => self.copy_data_properties(ins.arg as u32, st),
            DefineMethod | DefineMethodComputed => {
                let func = self.popx(st);
                let key = if ins.op == DefineMethodComputed {
                    let k = self.popx(st);
                    computed_key(k)
                } else {
                    self.atom_key(ins.atom)
                };
                let obj = self.pop(st);
                let flags = if ins.op == DefineMethodComputed { ins.arg as u32 } else { ins.arg2 };
                self.define_method(obj, key, flags, func, st);
            }
            DefineClass | DefineClassComputed => {
                let ctor = self.popx(st);
                let parent = self.popx(st);
                // (DefineClassComputed: the key under them stays, for `define_array_el`)
                self.define_class(ins.atom, ins.arg2, parent, ctor, st);
            }
            GetLoc | GetLocCheck | GetLocCheckthis => self.rd(self.local(ins.arg), st),
            GetArg => self.rd(Var::Local(ins.arg as usize), st),
            GetVarRef | GetVarRefCheck => self.rd(Var::Closure(ins.arg as usize), st),
            PutLoc | PutLocCheck | PutLocCheckInit | SetLoc => {
                let v = self.pop(st);
                let var = self.local(ins.arg);
                if ins.op == SetLoc || !self.field_key(&var, &v, st) {
                    self.store_var(var, ins.op == PutLocCheckInit, v, ins.op == SetLoc, st, out);
                }
            }
            PutArg | SetArg => {
                let v = self.pop(st);
                self.store_var(Var::Local(ins.arg as usize), false, v, ins.op == SetArg, st, out);
            }
            PutVarRef | PutVarRefCheck | PutVarRefCheckInit | SetVarRef => {
                let v = self.pop(st);
                self.store_var(
                    Var::Closure(ins.arg as usize),
                    ins.op == PutVarRefCheckInit,
                    v,
                    ins.op == SetVarRef,
                    st,
                    out,
                );
            }
            MakeLocRef | MakeArgRef | MakeVarRefRef | MakeVarRef => {
                let var = match ins.op {
                    MakeLocRef => self.local(ins.arg2 as i32),
                    MakeArgRef => Var::Local(ins.arg2 as usize),
                    MakeVarRefRef => Var::Closure(ins.arg2 as usize),
                    _ => Var::Global(ins.atom),
                };
                let t = self.read_var(&var);
                let m = self.mk(Mk::Ref(Box::new(t)));
                self.push(st, m);
                let p = self.mk(Mk::RefProp);
                self.push(st, p);
            }
            NipCatch => {
                let v = self.pop(st);
                while let Some(x) = st.pop() {
                    if matches!(self.mk_of(&x.e), Some(Mk::CatchOffset)) {
                        break;
                    }
                }
                st.push(v);
            }
            IteratorCloseReturn => {
                // QuickJS <= 2023: iter next catch ... ret -> ret iter next catch
                let v = self.pop(st);
                let mut catch = None;
                while let Some(x) = st.pop() {
                    if matches!(self.mk_of(&x.e), Some(Mk::CatchOffset)) {
                        catch = Some(x);
                        break;
                    }
                }
                let next = st.pop();
                let iter = st.pop();
                st.push(v);
                st.extend(iter);
                st.extend(next);
                st.extend(catch);
            }
            // the object of a `with`: see `with_block`
            ToObject
                if self
                    .insn(i + 1)
                    .is_some_and(|x| self.with_uses.contains_key(&x.arg) && matches!(x.op, SetLoc | PutLoc)) => {}
            ToObject => {
                let v = self.pop(st);
                self.pattern_start(v, false, st);
            }
            ForOfStart | ForAwaitOfStart => {
                let v = self.pop(st);
                self.pattern_start(v, true, st);
            }
            ForOfNext => self.pattern_next(ins.arg as usize, st),
            IteratorClose => {
                let a = self.pop(st);
                let _b = self.pop(st);
                let _c = self.pop(st);
                for x in [&a, &_b, &_c] {
                    if let Some(Mk::PatArr(p)) = self.mk_of(&x.e).cloned() {
                        self.pattern_done(p, st, out);
                    }
                }
            }
            Await => {
                let v = self.popx(st);
                self.push(st, Expr::Await(Box::new(v)))
            }
            Yield | YieldStar | YieldStarV2 | AsyncYieldStar => return self.yield_op(i, st),
            Neg | Plus | Not | Lnot | Typeof => {
                let a = self.popx(st);
                let op = match ins.op {
                    Neg => UnOp::Neg,
                    Plus => UnOp::Plus,
                    Not => UnOp::BitNot,
                    Typeof => UnOp::Typeof,
                    _ => UnOp::Not,
                };
                let e = match (op, a) {
                    (UnOp::Neg, Expr::Num(n)) if n != 0.0 => Expr::Num(-n),
                    (UnOp::Not, a) => negate(a),
                    (op, a) => Expr::Unary(op, Box::new(a)),
                };
                self.push(st, e)
            }
            Inc | Dec => {
                // After append, QuickJS advances a runtime index. An
                // element already advanced our literal; a bare inc is a hole.
                if ins.op == Inc {
                    if let [.., array, index] = st.as_mut_slice() {
                        if matches!(self.mk_of(&index.e), Some(Mk::ArrIdx)) {
                            if let Expr::Array(items) = &mut array.e {
                                if i == 0 || self.op_at(i - 1) != Some(DefineArrayEl) {
                                    items.push(None);
                                }
                                return Flow::Next;
                            }
                        }
                    }
                }
                let a = self.popx(st);
                let m = self.mk(Mk::IncOf(Box::new(a), ins.op == Inc));
                self.push(st, m)
            }
            PostInc | PostDec => {
                let a = self.popx(st);
                let pair = self.new_id();
                let inc = ins.op == PostInc;
                let old = self.mk(Mk::PostOld(pair, Box::new(a.clone())));
                let new = self.mk(Mk::PostNew(pair, Box::new(a), inc));
                self.push(st, old);
                self.push(st, new);
            }
            IncLoc | DecLoc => {
                self.inside |= self.has_own_values(0, st);
                let n = self.read_var(&self.local(ins.arg));
                out.push(Stmt::Expr(Expr::Update { inc: ins.op == IncLoc, prefix: false, arg: Box::new(n) }));
            }
            AddLoc => {
                let v = self.popx(st);
                self.inside |= self.has_own_values(0, st);
                let n = self.read_var(&self.local(ins.arg));
                out.push(Stmt::Expr(Expr::Assign("+", Box::new(Pattern::Target(Box::new(n))), Box::new(v))));
            }
            Delete => {
                let p = self.popx(st);
                let o = self.popx(st);
                self.push(st, Expr::Unary(UnOp::Delete, Box::new(index_expr(o, p))))
            }
            DeleteVar => {
                let n = self.read_var(&Var::Global(ins.atom));
                self.push(st, Expr::Unary(UnOp::Delete, Box::new(n)))
            }
            IsUndefinedOrNull => {
                let a = self.popx(st);
                self.push(st, Expr::Bin(BinOp::Eq, Box::new(a), Box::new(Expr::Null)))
            }
            IsUndefined => {
                let a = self.popx(st);
                self.push(st, Expr::Bin(BinOp::StrictEq, Box::new(a), Box::new(Expr::Undefined)))
            }
            IsNull => {
                let a = self.popx(st);
                self.push(st, Expr::Bin(BinOp::StrictEq, Box::new(a), Box::new(Expr::Null)))
            }
            TypeofIsUndefined | TypeofIsFunction => {
                let a = self.popx(st);
                let t = if ins.op == TypeofIsUndefined { "undefined" } else { "function" };
                self.push(
                    st,
                    Expr::Bin(
                        BinOp::StrictEq,
                        Box::new(Expr::Unary(UnOp::Typeof, Box::new(a))),
                        Box::new(Expr::str(t)),
                    ),
                )
            }
            AddBrand => {
                let _ = self.pop(st);
                let _ = self.pop(st);
            }
            op if binop(op).is_some() => {
                let b = self.popx(st);
                let a = self.popx(st);
                self.push(st, fold_bin(binop(op).unwrap(), a, b))
            }
            // Control flow is handled by the region driver.
            IfFalse | IfTrue | Goto | Catch | Gosub | Ret | ForInStart | ForInNext | WithGetVar | WithPutVar
            | WithDeleteVar | WithMakeRef | WithGetRef | WithGetRefUndef | IteratorGetValueDone | IteratorNext
            | IteratorCall | MulPow10 | MathMod => return self.control(i, end, st, out),
            other => {
                // Anything left: keep the stack shape and leave a note.
                let (pop, push) = stack_effect(&ins);
                for _ in 0..pop {
                    let _ = self.pop(st);
                }
                for _ in 0..push {
                    self.push(st, Expr::Raw(format!("/* {} */ undefined", other.info().name)));
                }
                self.warn(&format!("unsupported opcode {}", other.info().name));
            }
        }
        Flow::Next
    }

    /// Destructuring source under a property read, if any.
    fn pat_src_below(&self, ins: &crate::bytecode::insn::Insn, st: &Stack) -> Option<usize> {
        let off = match ins.op {
            Op::GetField | Op::GetField2 | Op::GetLength => 1,
            _ => 2,
        };
        let v = st.len().checked_sub(off).and_then(|i| st.get(i))?;
        match self.mk_of(&v.e) {
            Some(Mk::PatSrc(p)) => Some(*p),
            _ => None,
        }
    }

    /// `check_ctor_return; if_false L; drop; get_loc_checkthis; L: return`
    fn is_ctor_return(&self, i: usize) -> bool {
        self.insn(i + 1)
            .filter(|a| a.op == Op::IfFalse)
            .and_then(|a| a.target)
            .is_some_and(|t| self.op_at(self.idx(t)) == Some(Op::Return))
    }

    pub fn do_return(&mut self, v: Option<Expr>, out: &mut Vec<Stmt>) -> Flow {
        match self.role {
            Role::Script | Role::Module => {
                // nothing says `return` here: only the last instruction ends it
                if self.cur + 1 < self.code.insns.len() {
                    self.trouble += 1;
                }
                if let Some(e) = v {
                    if !matches!(e, Expr::Undefined) && !matches!(self.mk_of(&e), Some(Mk::RetVal)) {
                        self.emit_effect(e, out);
                    }
                }
            }
            _ => {
                let v = v.filter(|e| !matches!(self.mk_of(e), Some(Mk::RetVal)));
                out.push(Stmt::Return(v));
            }
        }
        Flow::Stop
    }

    /// Values still on the stack when the function returns: the optimiser
    /// removes the `drop`s before a return, so their side effects must be
    /// emitted here.
    pub(super) fn flush_stack(&mut self, st: &mut Stack, out: &mut Vec<Stmt>) {
        self.finish_patterns(st, out);
        // (`x;` at the end, which throws if there is no `x`)
        let last = st.last().filter(|v| is_read(&v.e)).cloned();
        if let Some(v) = last.filter(|v| self.may_throw(self.cur) && !self.consumed.contains(&v.id)) {
            st.pop();
            self.flush_stack(st, out);
            out.push(Stmt::Expr(v.e));
            return;
        }
        let pending: Vec<SVal> = std::mem::take(st);
        let mut seen = std::collections::HashSet::new();
        for v in pending {
            if self.consumed.contains(&v.id) || !seen.insert(v.id) || matches!(v.e, Expr::Internal(_)) {
                continue;
            }
            self.emit_effect(v.e, out);
        }
    }

    /// A value is discarded.
    pub fn drop_value(&mut self, v: SVal, st: &mut Stack, out: &mut Vec<Stmt>) {
        if self.consumed.contains(&v.id) || sval_ids_contains(st, v.id) {
            return;
        }
        if let Some(m) = self.mk_of(&v.e).cloned() {
            match m {
                Mk::PatSrc(p) => self.pattern_done(p, st, out),
                Mk::PostOld(..) | Mk::PostNew(..) | Mk::IncOf(..) => {
                    let e = self.materialize(v.e);
                    self.emit_effect(e, out);
                }
                Mk::ClassCtor(c) => {
                    let e = Expr::Class(Box::new(self.build_class(c)));
                    out.push(Stmt::Expr(e));
                }
                _ => {}
            }
            return;
        }
        self.inside |= self.has_own_values(v.id, st);
        self.emit_effect(v.e, out);
    }

    /// Does an expression of this region still wait on the stack?
    fn has_own_values(&self, id: u32, st: &Stack) -> bool {
        let base = self.stack_base.min(st.len());
        self.pure_depth == 0
            && st[base..].iter().any(|v| {
                // (`with (o) x = (f(), 1)` looks for `x` first)
                // (a function in the `with` does too)
                let with = || !self.in_with.is_empty() || self.code.insns.iter().any(|x| x.op == Op::WithMakeRef);
                let place = matches!(self.mk_of(&v.e), Some(Mk::Ref(_))) && with();
                v.id != id
                    && (place || !matches!(v.e, Expr::Internal(_)))
                    && !self.consumed.contains(&v.id)
                    && !st[..base].iter().any(|b| b.id == v.id)
            })
    }

    /// The effect `e` becomes a statement ahead of the pending values:
    ///   `b | (++b, a)`: the pending `b` keeps its old value
    ///   `c + (f(), c)`: `f` may change `c` (or anything but locals)
    pub fn spill_before(&mut self, e: &Expr, st: &mut Stack, out: &mut Vec<Stmt>) {
        if opaque_effect(e) {
            self.spill_unstable(0, st, out);
        }
        for t in written_targets(e) {
            self.spill_readers(&t, 0, st, out);
        }
    }

    // ---------------------------------------------------------- stores --

    fn decl_kind_for(&mut self, v: &Var, init: bool) -> Option<DeclKind> {
        match v {
            Var::Local(i) => {
                let i = *i;
                if i < self.arg_count() || i >= self.declared.len() || self.declared[i] {
                    return None;
                }
                let vd = &self.f.vardefs[i];
                // (no statement fits inside an expression)
                if self.pure_depth > 0 && !vd.is_const && !vd.is_lexical {
                    self.hoisted.push(i);
                }
                if self.hoisted.contains(&i) {
                    return None;
                }
                self.declared[i] = true;
                if vd.var_kind == 3 {
                    return None;
                }
                Some(if vd.is_const {
                    DeclKind::Const
                } else if vd.is_lexical {
                    DeclKind::Let
                } else {
                    DeclKind::Var
                })
            }
            Var::Global(a) => {
                let name = self.global_name(*a);
                if self.declared_globals.contains(&name) {
                    return None;
                }
                let kind = self.globals.iter().find(|(n, _)| *n == name).and_then(|(_, k)| *k);
                match kind {
                    // `var x` is declared where it is first assigned
                    Some(DeclKind::Var) if self.pure_depth == 0 && self.role == Role::Script => {
                        self.declared_globals.insert(name);
                        Some(DeclKind::Var)
                    }
                    Some(DeclKind::Var) | None => None,
                    Some(_) if !init => None,
                    Some(k) => {
                        self.declared_globals.insert(name);
                        Some(k)
                    }
                }
            }
            Var::Closure(i) => {
                if self.role != Role::Module {
                    return None;
                }
                let name = self.var_name(v);
                if self.declared_globals.contains(&name) {
                    return None;
                }
                self.declared_globals.insert(name);
                let cv = self.f.closure_vars.get(*i)?;
                Some(if cv.is_const {
                    DeclKind::Const
                } else if cv.is_lexical {
                    DeclKind::Let
                } else {
                    DeclKind::Var
                })
            }
        }
    }

    /// Is every pending value on the stack free of side effects?
    fn stack_is_clean(&self, st: &Stack) -> bool {
        st.iter().all(|v| matches!(v.e, Expr::Internal(_)) || v.e.is_pure())
    }

    /// Store into a variable.
    pub fn store_var(&mut self, var: Var, init: bool, v: SVal, keep: bool, st: &mut Stack, out: &mut Vec<Stmt>) {
        // (where a direct `eval` puts its `var`s: `eval` makes its own)
        if !keep && matches!(&v.e, Expr::Raw(r) if r.starts_with("/* var object")) {
            return;
        }
        let name = self.var_name(&var);
        match name.as_str() {
            "<ret>" => {
                if keep {
                    st.push(v);
                    return;
                }
                if let Some(Mk::ClassCtor(c)) = self.mk_of(&v.e).cloned() {
                    let e = Expr::Class(Box::new(self.build_class(c)));
                    out.push(Stmt::Expr(e));
                    return;
                }
                let e = self.val(v);
                match &e {
                    Expr::Undefined | Expr::Internal(_) => {}
                    e if is_read(e) && self.may_throw(self.cur) => out.push(Stmt::Expr(e.clone())),
                    e if self.is_idle(e) => {}
                    _ => out.push(Stmt::Expr(e)),
                }
                return;
            }
            "this" => {
                let e = self.val(v);
                if matches!(e, Expr::SuperCall(_)) {
                    if keep || self.pure_depth > 0 {
                        // super() used as a value: its result is `this`.
                        st.push(SVal { e: Expr::Seq(vec![e, Expr::This]), id: 0 });
                        let last = st.last_mut().unwrap();
                        last.id = 0;
                        return;
                    }
                    out.push(Stmt::Expr(e));
                    // remove a copy (dup) of the call left on the stack
                    if let Some(pos) = st.iter().rposition(|x| matches!(x.e, Expr::SuperCall(_))) {
                        st[pos].e = Expr::This;
                    }
                } else if keep {
                    self.push(st, Expr::This);
                }
                return;
            }
            // (what the script stores there is no other value)
            "arguments" if !matches!(&v.e, Expr::Id(n) if n == "arguments") => {}
            "new.target" | "arguments" | "this.active_func" | "<home_object>" | "<brand>" => {
                if keep {
                    st.push(v);
                }
                return;
            }
            "<class_fields_init>" => {
                if let Expr::Func(f) = self.materialize(v.e.clone()) {
                    if let Some(c) = self.current_class(st) {
                        let k = self.store_func(f);
                        Rc::make_mut(&mut self.classes[c]).fields_init = Some(k);
                    }
                }
                if keep {
                    st.push(v);
                }
                return;
            }
            n if n.starts_with('#') => {
                // private method: `#m() {}`
                if let (Some(&(c, is_static)), Expr::Func(f)) = (self.home_of.get(&v.id), &v.e) {
                    let mut f = f.clone();
                    let kind = match n.split_once('<') {
                        Some((_, "get>")) => MethodKind::Get,
                        Some(_) => MethodKind::Set,
                        None => MethodKind::Method,
                    };
                    f.style = FuncStyle::Method;
                    f.name = None;
                    let key = PropKey::Private(bare(n.trim_start_matches('#')).to_string());
                    Rc::make_mut(&mut self.classes[c]).members.push(ClassMember {
                        is_static,
                        key,
                        kind: ClassMemberKind::Method(kind, f),
                    });
                }
                if keep {
                    st.push(v);
                }
                return;
            }
            _ => {}
        }
        let target = self.read_var(&var);
        // Destructuring / loop bindings.
        if let Some(m) = self.mk_of(&v.e).cloned() {
            match m {
                Mk::IterValue(slot) => {
                    let decl = self.decl_kind_for(&var, init);
                    self.loop_bind[slot] = Some(ForBinding { decl, pat: Pattern::Target(Box::new(target)) });
                    return;
                }
                Mk::ClassCtor(c) => {
                    let cname = self.classes[c].name.clone();
                    if keep
                        && self.class_inner_binding(&var)
                        && (self.pure_depth == 0 || cname.as_deref() == Some(name.as_str()))
                    {
                        // inner class-name binding
                        self.mark_declared(&var);
                        st.push(v);
                        return;
                    }
                    let decl = self.decl_kind_for(&var, init);
                    let copy = st.iter().rposition(|x| x.id == v.id);
                    if let (Some(kind), None, false) = (decl, copy, keep) {
                        let cls = self.build_class(c);
                        if kind == DeclKind::Let && cls.name.as_deref() == Some(name.as_str()) {
                            out.push(Stmt::Class(Box::new(cls)));
                        } else {
                            out.push(Stmt::Decl(
                                kind,
                                vec![(Pattern::Target(Box::new(target)), Some(Expr::Class(Box::new(cls))))],
                            ));
                        }
                        return;
                    }
                    let e = Expr::Class(Box::new(self.build_class(c)));
                    self.finish_store(Pattern::Target(Box::new(target)), decl, e, v.id, keep, true, st, out);
                    return;
                }
                _ => {}
            }
        }
        if self.pattern_store(Pattern::Target(Box::new(target.clone())), Some((&var, init)), &v) {
            return;
        }
        // x++ / ++x
        if let Some(m) = self.mk_of(&v.e).cloned() {
            match m {
                Mk::PostNew(pair, x, inc) if holds(&x, &target) => {
                    let upd = update(*x, target.clone(), inc, false);
                    self.replace_post_old(pair, upd, st, out);
                    // `set_*` keeps the new value: `c++ & c`
                    if keep {
                        self.push(st, target);
                    }
                    return;
                }
                Mk::IncOf(x, inc) if holds(&x, &target) => {
                    let upd = update(*x, target, inc, true);
                    self.finish_value(upd, v.id, keep, st, out);
                    return;
                }
                _ => {}
            }
        }
        let value = self.val(v.clone());
        // no-op copies (`a = a`)
        // (`x = x` throws when there is no `x`)
        let does_nothing = keep || !matches!(var, Var::Global(_));
        if value == target && does_nothing {
            if keep {
                st.push(v);
            } else if let Some(pos) = st.iter().rposition(|x| x.id == v.id) {
                st[pos].e = target;
            }
            if let Var::Local(i) = var {
                // (one with the name of a parameter, or of the function,
                // starts with that value)
                let args = &self.env.vardef_names[..self.arg_count()];
                let own = self.env.func_name.as_ref() == Some(&name);
                // (or of a variable in the pattern of a parameter)
                let bound = (args.len()..self.declared.len()).any(|k| {
                    k != i && self.declared[k] && self.env.vardef_names[k] == name && self.f.vardefs[k].is_lexical
                });
                if i < self.declared.len()
                    && self.f.vardefs[i].scope_level == 0
                    && (args.contains(&name) || own || bound)
                {
                    self.declared[i] = true;
                }
            }
            return;
        }
        // Function declarations.
        if let Expr::Func(f) = &value {
            if self.is_function_decl_var(&var) && !keep && !sval_ids_contains(st, v.id) {
                let mut f = f.clone();
                f.name = Some(name.clone());
                if f.style == FuncStyle::Arrow {
                    // not a declaration
                } else {
                    f.style = FuncStyle::Normal;
                    self.mark_declared(&var);
                    out.push(Stmt::Func(f));
                    return;
                }
            }
        }
        let decl = self.decl_kind_for(&var, init);
        self.finish_store(Pattern::Target(Box::new(target)), decl, value, v.id, keep, true, st, out);
    }

    fn mark_declared(&mut self, var: &Var) {
        match var {
            Var::Local(i) if *i < self.declared.len() => self.declared[*i] = true,
            Var::Global(_) | Var::Closure(_) => {
                let n = self.var_name(var);
                self.declared_globals.insert(n);
            }
            _ => {}
        }
    }

    fn class_inner_binding(&self, var: &Var) -> bool {
        match var {
            Var::Local(i) => self.f.vardefs.get(*i).is_some_and(|vd| vd.is_lexical && vd.is_const),
            _ => false,
        }
    }

    fn is_function_decl_var(&self, var: &Var) -> bool {
        match var {
            Var::Local(i) => self.f.vardefs.get(*i).is_some_and(|vd| vd.var_kind == 1 || vd.var_kind == 2),
            Var::Closure(i) => {
                // (QuickJS 2026 tells which are functions)
                let declared = |cv: &ClosureVar| {
                    cv.is_local || cv.closure_type == CLOSURE_MODULE_DECL && cv.var_kind == VAR_GLOBAL_FUNCTION_DECL
                };
                let vars = &self.f.closure_vars;
                self.role == Role::Module && vars.get(*i).is_some_and(|cv| !cv.is_lexical && declared(cv))
            }
            Var::Global(_) => false,
        }
    }

    /// Store into an arbitrary assignment target (member, reference).
    pub fn store_lhs(&mut self, target: Expr, v: SVal, st: &mut Stack, out: &mut Vec<Stmt>) {
        let updates = std::mem::take(&mut self.updates);
        self.last_store = (updates || !is_simple_place(&target)).then(|| (target.clone(), updates));
        if let Some(Mk::IterValue(slot)) = self.mk_of(&v.e).cloned() {
            self.loop_bind[slot] = Some(ForBinding { decl: None, pat: Pattern::Target(Box::new(target)) });
            return;
        }
        if self.pattern_store(Pattern::Target(Box::new(target.clone())), None, &v) {
            return;
        }
        if let Some(m) = self.mk_of(&v.e).cloned() {
            match m {
                Mk::PostNew(pair, x, inc) if holds(&x, &target) => {
                    let upd = update(*x, target, inc, false);
                    self.replace_post_old(pair, upd, st, out);
                    return;
                }
                Mk::IncOf(x, inc) if holds(&x, &target) => {
                    let upd = update(*x, target, inc, true);
                    self.finish_value(upd, v.id, false, st, out);
                    return;
                }
                _ => {}
            }
        }
        let value = self.val(v.clone());
        self.updates = updates;
        self.finish_store(Pattern::Target(Box::new(target)), None, value, v.id, false, false, st, out);
    }

    fn replace_post_old(&mut self, pair: u32, upd: Expr, st: &mut Stack, out: &mut Vec<Stmt>) {
        let pos = st.iter().rposition(|x| matches!(self.mk_of(&x.e), Some(Mk::PostOld(p, ..)) if *p == pair));
        match pos {
            Some(p) => {
                let id = self.new_id();
                st[p] = SVal { e: upd, id };
            }
            None => {
                self.inside |= self.has_own_values(0, st);
                out.push(Stmt::Expr(upd))
            }
        }
    }

    /// A value-producing update expression: replace a kept copy or emit.
    fn finish_value(&mut self, e: Expr, id: u32, keep: bool, st: &mut Stack, out: &mut Vec<Stmt>) {
        if keep {
            self.push(st, e);
            return;
        }
        if let Some(pos) = st.iter().rposition(|x| x.id == id) {
            let nid = self.new_id();
            st[pos] = SVal { e, id: nid };
            return;
        }
        self.inside |= self.has_own_values(id, st);
        out.push(Stmt::Expr(e));
    }

    /// Can a call change the value of `e`?  Literals, functions and the
    /// function's own locals that no closure captures stay put.
    fn stable(&self, e: &Expr) -> bool {
        let mut ok = true;
        super::passes::visit_expr(e, &mut |x| match x {
            Expr::Id(n) => {
                let mut local = false;
                for (i, vn) in self.env.vardef_names.iter().enumerate() {
                    if vn == n {
                        local = true;
                        if self.f.vardefs.get(i).map_or(true, |vd| vd.is_captured) {
                            ok = false;
                        }
                    }
                }
                // or a name nothing in the program assigns
                let base = n.split('$').next().unwrap_or(n);
                ok &= local || !written_names(self.prog).contains(base);
            }
            e if e.is_literal() => {}
            Expr::This
            | Expr::Super
            | Expr::Func(_)
            | Expr::Unary(..)
            | Expr::Bin(..)
            | Expr::Logical(..)
            | Expr::Cond(..) => {}
            Expr::Array(_) | Expr::Template(..) | Expr::Seq(_) => {}
            e if e.is_template_object() => {}
            Expr::Raw(r) if r == TEMPLATE_OBJECT => {}
            _ => ok = false,
        });
        ok
    }

    /// Values of this region that a following opaque effect (a call...)
    /// could change or must follow: evaluate them into temporaries first.
    fn spill_unstable(&mut self, id: u32, st: &mut Stack, out: &mut Vec<Stmt>) {
        if self.pure_depth > 0 {
            return;
        }
        let base = self.stack_base.min(st.len());
        let inherited: Vec<u32> = st[..base].iter().map(|v| v.id).collect();
        let mut seen = Vec::new();
        for k in base..st.len() {
            let v = st[k].clone();
            if v.id == id
                || seen.contains(&v.id)
                || inherited.contains(&v.id)
                || matches!(v.e, Expr::Internal(_))
                || self.consumed.contains(&v.id)
                || self.stable(&v.e)
            {
                continue;
            }
            seen.push(v.id);
            let tmp = self.new_tmp();
            let e = self.materialize(v.e);
            out.push(Stmt::Expr(Expr::Assign("", Box::new(Pattern::Target(Box::new(Expr::id(&tmp)))), Box::new(e))));
            for x in st.iter_mut().filter(|x| x.id == v.id) {
                x.e = Expr::id(&tmp);
            }
        }
    }

    /// An assignment to `target` is about to become a statement: values on
    /// the stack that read `target` must keep the old value.
    ///   `x = b | (++b, a)` reads `b` before incrementing it.
    fn spill_readers(&mut self, target: &Expr, id: u32, st: &mut Stack, out: &mut Vec<Stmt>) {
        if self.pure_depth > 0 {
            return;
        }
        // only values of this region: the statements go to its body
        let base = self.stack_base.min(st.len());
        let inherited: Vec<u32> = st[..base].iter().map(|v| v.id).collect();
        let readers: Vec<u32> = st[base..]
            .iter()
            .filter(|v| v.id != id && !matches!(v.e, Expr::Internal(_)) && !self.consumed.contains(&v.id))
            .filter(|v| !inherited.contains(&v.id))
            .filter(|v| {
                let mut hit = false;
                super::passes::visit_expr(&v.e, &mut |x| hit |= x == target);
                hit
            })
            .map(|v| v.id)
            .collect();
        for rid in readers {
            let Some(v) = st.iter().find(|v| v.id == rid).cloned() else { continue };
            let tmp = self.new_tmp();
            let e = self.materialize(v.e);
            out.push(Stmt::Expr(Expr::Assign("", Box::new(Pattern::Target(Box::new(Expr::id(&tmp)))), Box::new(e))));
            for x in st.iter_mut().filter(|x| x.id == rid) {
                x.e = Expr::id(&tmp);
            }
        }
    }

    /// The object and the key on top of the stack (`n` values) are about to be
    /// read.  A store with copies of them updates that place: `o[f()] += x`
    /// calls `f` once, unlike `o[f()] = o[f()] + x`.
    pub fn note_read(&mut self, st: &Stack, n: usize) {
        let Some(at) = st.len().checked_sub(n) else { return };
        let ids: Vec<u32> = st[at..].iter().map(|v| v.id).collect();
        if ids.iter().all(|id| st[..at].iter().any(|v| v.id == *id)) {
            self.places.extend(ids);
        }
    }

    fn was_read(&self, st: &Stack, n: usize) -> bool {
        st.len() >= n && st[st.len() - n..].iter().all(|v| self.places.contains(&v.id))
    }

    /// Complete an assignment `target = value`.
    #[allow(clippy::too_many_arguments)]
    fn finish_store(
        &mut self,
        target: Pattern,
        decl: Option<DeclKind>,
        value: Expr,
        id: u32,
        keep: bool,
        is_var: bool,
        st: &mut Stack,
        out: &mut Vec<Stmt>,
    ) {
        let copy = st.iter().rposition(|x| x.id == id);
        let as_value = keep || copy.is_some();
        let target_expr = match &target {
            Pattern::Target(t) => Some((**t).clone()),
            _ => None,
        };
        // compound assignment `x = x op y` -> `x op= y`
        let updates = std::mem::take(&mut self.updates);
        let (op, value) = match decl {
            // (`let x = x + 1` throws)
            Some(DeclKind::Const | DeclKind::Let) => ("", value),
            _ => compound(&target_expr, value, updates),
        };
        // the assignment becomes a statement ahead of the pending values
        if !as_value && self.has_own_values(id, st) {
            if decl.is_none() {
                self.inside = true;
            } else {
                self.spill_before(&value, st, out);
                if let Some(t) = &target_expr {
                    self.spill_readers(t, id, st, out);
                }
            }
        }
        if !as_value {
            match decl {
                Some(k) if op.is_empty() => out.push(Stmt::Decl(k, vec![(target, Some(value))])),
                Some(k) => {
                    out.push(Stmt::Decl(k, vec![(target.clone(), None)]));
                    out.push(Stmt::Expr(Expr::Assign(op, Box::new(target), Box::new(value))));
                }
                None => out.push(Stmt::Expr(Expr::Assign(op, Box::new(target), Box::new(value)))),
            }
            return;
        }
        // The assigned value is used again.
        let mut rest = st.clone();
        if let Some(p) = copy {
            rest.remove(p);
        }
        // (an opaque value would run ahead of the pending values: keep the
        // assignment inline, `foo(x = bar())`)
        if is_var
            && self.pure_depth == 0
            && !self.holding
            && self.stack_is_clean(&rest)
            && !written_targets(&value).iter().any(|t| rest.iter().any(|v| reads(&v.e, t)))
            && (!opaque_effect(&value) || rest.iter().all(|v| matches!(v.e, Expr::Internal(_)) || self.stable(&v.e)))
            && !target_expr.as_ref().is_some_and(|t| rest.iter().any(|v| reads(&v.e, t)))
        {
            match decl {
                Some(k) if op.is_empty() => out.push(Stmt::Decl(k, vec![(target.clone(), Some(value))])),
                Some(k) => {
                    out.push(Stmt::Decl(k, vec![(target.clone(), None)]));
                    out.push(Stmt::Expr(Expr::Assign(op, Box::new(target.clone()), Box::new(value))));
                }
                None => out.push(Stmt::Expr(Expr::Assign(op, Box::new(target.clone()), Box::new(value)))),
            }
            let read = target_expr.unwrap_or(Expr::Undefined);
            let nid = self.new_id();
            match copy {
                Some(p) if !keep => st[p] = SVal { e: read, id: nid },
                _ => st.push(SVal { e: read, id: nid }),
            }
            return;
        }
        if let Some(k) = decl {
            out.push(Stmt::Decl(k, vec![(target.clone(), None)]));
        }
        let e = Expr::Assign(op, Box::new(target), Box::new(value));
        let nid = self.new_id();
        match copy {
            Some(p) if !keep => st[p] = SVal { e, id: nid },
            _ => st.push(SVal { e, id: nid }),
        }
    }

    // ------------------------------------------------- object literals --

    fn define_field(&mut self, mut o: SVal, key: PropKey, v: Expr, st: &mut Stack, out: &mut Vec<Stmt>) {
        match &mut o.e {
            Expr::Object(props) => {
                let p = match (&key, &v) {
                    (PropKey::Name(n), Expr::Id(id)) if n.eq_str(id) => Prop::Shorthand(id.clone()),
                    (PropKey::Name(n), _) if n.eq_str("__proto__") => {
                        Prop::KeyValue(PropKey::Computed(Box::new(Expr::Str(n.clone()))), v)
                    }
                    _ => Prop::KeyValue(key, v),
                };
                props.push(p);
            }
            Expr::Array(items) if matches!(&key, PropKey::Name(n) if n.to_string_lossy().parse::<usize>().is_ok()) => {
                let PropKey::Name(n) = &key else { unreachable!() };
                let k: usize = n.to_string_lossy().parse().unwrap();
                if k >= items.len() && k < items.len() + 10_000 {
                    while items.len() < k {
                        items.push(None);
                    }
                    items.push(Some(v));
                } else {
                    let t = index_expr(o.e.clone(), Expr::Num(k as f64));
                    out.push(Stmt::Expr(Expr::Assign("", Box::new(Pattern::Target(Box::new(t))), Box::new(v))));
                }
            }
            _ => {
                // Defining a property on something else: emit as
                // Object.defineProperty-like assignment.
                let t = match key {
                    PropKey::Name(n) => member(o.e.clone(), n),
                    PropKey::Computed(k) => index_expr(o.e.clone(), *k),
                    PropKey::Private(n) => Expr::Private { obj: Box::new(o.e.clone()), name: n, optional: false },
                };
                // on `this`: a class field (see func::fields_from)
                let op = if o.e == Expr::This { "define" } else { "" };
                out.push(Stmt::Expr(Expr::Assign(op, Box::new(Pattern::Target(Box::new(t))), Box::new(v))));
            }
        }
        st.push(o);
    }

    fn define_method(&mut self, mut obj: SVal, key: PropKey, flags: u32, func: Expr, st: &mut Stack) {
        let kind = match flags & 3 {
            1 => MethodKind::Get,
            2 => MethodKind::Set,
            _ => MethodKind::Method,
        };
        let mut f = match func {
            Expr::Func(f) => f,
            other => {
                // not a closure: store as a plain property
                if let Expr::Object(props) = &mut obj.e {
                    props.push(Prop::KeyValue(key, other));
                }
                st.push(obj);
                return;
            }
        };
        f.style = match kind {
            MethodKind::Get => FuncStyle::Getter,
            MethodKind::Set => FuncStyle::Setter,
            MethodKind::Method => FuncStyle::Method,
        };
        f.name = None;
        match self.mk_of(&obj.e).cloned() {
            Some(Mk::ClassProto(c)) | Some(Mk::ClassCtor(c)) => {
                let is_static = matches!(self.mk_of(&obj.e), Some(Mk::ClassCtor(_)));
                Rc::make_mut(&mut self.classes[c]).members.push(ClassMember {
                    is_static,
                    key,
                    kind: ClassMemberKind::Method(kind, f),
                });
            }
            _ => {
                if let Expr::Object(props) = &mut obj.e {
                    props.push(Prop::Method(key, kind, f));
                }
            }
        }
        st.push(obj);
    }

    fn copy_data_properties(&mut self, mask: u32, st: &mut Stack) {
        let n = st.len();
        let t_off = (mask & 3) as usize;
        let s_off = ((mask >> 2) & 7) as usize;
        if n < 1 + t_off.max(s_off) {
            return;
        }
        let src_pos = n - 1 - s_off;
        let tgt_pos = n - 1 - t_off;
        if let Some(Mk::PatSrc(p)) = self.mk_of(&st[src_pos].e).cloned() {
            let x_off = ((mask >> 5) & 7) as usize;
            if x_off > 0 && n > x_off {
                let id = st[n - 1 - x_off].id;
                self.consumed.insert(id);
            }
            let m = self.mk(Mk::PatRestObj(p));
            let id = self.new_id();
            st[tgt_pos] = SVal { e: m, id };
            return;
        }
        let src = self.materialize(st[src_pos].e.clone());
        self.consumed.insert(st[src_pos].id);
        if let Expr::Object(props) = &mut st[tgt_pos].e {
            props.push(Prop::Spread(src));
        }
    }

    // ------------------------------------------------------- classes --

    fn define_class(&mut self, atom: u32, flags: u32, parent: Expr, ctor: Expr, st: &mut Stack) {
        let name = if atom == 0 || self.prog.atoms.text(atom).is_empty() { None } else { Some(self.global_name(atom)) };
        let derived = flags & 1 != 0;
        let mut cb = ClassBuild { name, derived, ..Default::default() };
        if derived {
            cb.extends = Some(parent);
        }
        if let Expr::Func(f) = ctor {
            cb.ctor = Some(self.store_func(f));
        }
        self.classes.push(Rc::new(cb));
        let c = self.classes.len() - 1;
        let ctor_m = self.mk(Mk::ClassCtor(c));
        let proto_m = self.mk(Mk::ClassProto(c));
        self.push(st, ctor_m);
        self.push(st, proto_m);
    }

    /// Is this the computed key of a field, on its way to a variable of the
    /// compiler?  The class keeps it.
    fn field_key(&mut self, var: &Var, v: &SVal, st: &Stack) -> bool {
        if self.cur == 0 || self.op_at(self.cur - 1) != Some(Op::ToPropkey) {
            return false;
        }
        // nothing but the class and its prototype is under it
        let Some(Mk::ClassCtor(c) | Mk::ClassProto(c)) = st.last().and_then(|v| self.mk_of(&v.e)) else {
            return false;
        };
        let c = *c;
        let variable = self.var_name(var);
        let key = self.val(v.clone());
        let class = Rc::make_mut(&mut self.classes[c]);
        class.field_keys.push(FieldKey { variable, key, before: class.members.len() });
        true
    }

    fn current_class(&self, st: &Stack) -> Option<usize> {
        st.iter().rev().find_map(|v| match self.mk_of(&v.e) {
            Some(Mk::ClassCtor(c)) | Some(Mk::ClassProto(c)) => Some(*c),
            _ => None,
        })
    }

    // ------------------------------------------------------- patterns --

    /// `to_object` / `for_of_start` outside of a loop: destructuring.
    fn pattern_start(&mut self, v: SVal, is_array: bool, st: &mut Stack) {
        let parent = self.pattern_parent(&v.e);
        let mut b = PatBuild { is_array, ..Default::default() };
        match parent {
            Some((p, slot, default)) => b.parent = Some((p, slot, default)),
            None => b.source = Some(v),
        }
        self.pats.push(b);
        let p = self.pats.len() - 1;
        if is_array {
            let m = self.mk(Mk::PatArr(p));
            self.push(st, m);
            let a = self.mk(Mk::IterSlot);
            self.push(st, a);
            let b = self.mk(Mk::CatchOffset);
            self.push(st, b);
        } else {
            let m = self.mk(Mk::PatSrc(p));
            self.push(st, m);
        }
    }

    /// Is `e` a destructuring element value (possibly with a default)?
    fn pattern_parent(&self, e: &Expr) -> Option<(usize, PatSlot, Option<Expr>)> {
        match e {
            Expr::Internal(_) => match self.mk_of(e) {
                Some(Mk::PatValue(p, s)) => Some((*p, s.clone(), None)),
                Some(Mk::PatRestArr(p)) => Some((*p, PatSlot::Rest, None)),
                _ => None,
            },
            Expr::Cond(c, d, x) => {
                let Expr::Bin(BinOp::StrictEq, a, u) = &**c else { return None };
                if **u != Expr::Undefined || **a != **x {
                    return None;
                }
                match self.mk_of(x) {
                    Some(Mk::PatValue(p, s)) => Some((*p, s.clone(), Some((**d).clone()))),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn pattern_next(&mut self, off: usize, st: &mut Stack) {
        let n = st.len();
        let it = if n >= 3 + off { Some(n - 3 - off) } else { None };
        let p = it.and_then(|i| match self.mk_of(&st[i].e) {
            Some(Mk::PatArr(p)) => Some(*p),
            _ => None,
        });
        match p {
            Some(p) => {
                let idx = self.pats[p].next_index;
                self.pats[p].next_index += 1;
                self.pats[p].elems.push(None);
                let v = self.mk(Mk::PatValue(p, PatSlot::Index(idx)));
                self.push(st, v);
                let d = self.mk(Mk::Done);
                self.push(st, d);
            }
            None => {
                self.push(st, Expr::Raw("/* iterator value */ undefined".into()));
                let d = self.mk(Mk::Done);
                self.push(st, d);
            }
        }
    }

    /// If `v` is a destructuring element, record the store and return true.
    pub fn pattern_store(&mut self, target: Pattern, var: Option<(&Var, bool)>, v: &SVal) -> bool {
        let (p, slot, default) = if let Some(x) = self.pattern_parent(&v.e) {
            x
        } else {
            match self.mk_of(&v.e).cloned() {
                Some(Mk::PatRestObj(p)) => {
                    let decl = var.and_then(|(var, init)| self.decl_kind_for(var, init));
                    self.pats[p].decls.push(decl);
                    if let (Some(_), Pattern::Target(t)) = (decl, &target) {
                        self.pats[p].fresh.push((**t).clone());
                    }
                    self.pats[p].rest = Some(target);
                    return true;
                }
                _ => return false,
            }
        };
        let decl = var.and_then(|(var, init)| self.decl_kind_for(var, init));
        self.pats[p].decls.push(decl);
        if let (Some(_), Pattern::Target(t)) = (decl, &target) {
            self.pats[p].fresh.push((**t).clone());
        }
        let el = PatElem { pat: target, default };
        self.pattern_add(p, slot, el);
        true
    }

    fn pattern_add(&mut self, p: usize, slot: PatSlot, el: PatElem) {
        let b = &mut self.pats[p];
        match slot {
            PatSlot::Index(i) => {
                while b.elems.len() <= i {
                    b.elems.push(None);
                }
                b.elems[i] = Some(el);
            }
            PatSlot::Key(k) => b.props.push((k, el)),
            PatSlot::Rest => b.rest = Some(el.pat),
        }
    }

    fn pattern_build(&self, p: usize) -> Pattern {
        let b = &self.pats[p];
        if b.is_array {
            Pattern::Array(b.elems.clone(), b.rest.clone().map(Box::new))
        } else {
            Pattern::Object(b.props.clone(), b.rest.clone().map(Box::new))
        }
    }

    /// A destructuring pattern is complete.
    pub fn pattern_done(&mut self, p: usize, st: &mut Stack, out: &mut Vec<Stmt>) {
        let pat = self.pattern_build(p);
        let b = self.pats[p].clone();
        if let Some((parent, slot, default)) = b.parent {
            self.pats[parent].decls.extend(b.decls.iter().cloned());
            self.pats[parent].fresh.extend(b.fresh);
            self.pattern_add(parent, slot, PatElem { pat, default });
            return;
        }
        let Some(src) = b.source else { return };
        if let Some(Mk::IterValue(slot)) = self.mk_of(&src.e).cloned() {
            let decl = b.decls.iter().flatten().next().cloned();
            self.loop_bind[slot] = Some(ForBinding { decl, pat });
            return;
        }
        let source = self.materialize(src.e.clone());
        let decl = b.decls.iter().flatten().next().cloned();
        let all_decl = b.decls.iter().all(|d| d.is_some());
        let copy = st.iter().rposition(|x| x.id == src.id);
        match (copy, decl) {
            (None, Some(k)) if all_decl => out.push(Stmt::Decl(k, vec![(pat, Some(source))])),
            (copy, _) => {
                // declare the new bindings first
                if let Some(k) = decl {
                    let kind = if k == DeclKind::Var { k } else { DeclKind::Let };
                    let names = b.fresh.into_iter().map(|x| (Pattern::Target(Box::new(x)), None)).collect();
                    out.push(Stmt::Decl(kind, names));
                }
                let e = Expr::Assign("", Box::new(pat), Box::new(source));
                match copy {
                    Some(pos) => {
                        let id = self.new_id();
                        st[pos] = SVal { e, id };
                    }
                    None => out.push(Stmt::Expr(e)),
                }
            }
        }
    }

    // --------------------------------------------------------- yield --

    fn yield_op(&mut self, i: usize, st: &mut Stack) -> Flow {
        let ins = self.code.insns[i].clone();
        let v = self.popx(st);
        let is_async_gen = self.f.flags.func_kind == 3;
        let arg = match v {
            Expr::Await(x) if is_async_gen && ins.op == Op::Yield => *x,
            x => x,
        };
        let e = match ins.op {
            Op::Yield => Expr::Yield(if matches!(arg, Expr::Undefined) { None } else { Some(Box::new(arg)) }, false),
            _ => Expr::Yield(Some(Box::new(arg)), true),
        };
        // yield; if_false L; [await;] return_async; L:
        if let Some(n) = self.insn(i + 1) {
            if n.op == Op::IfFalse {
                if let Some(t) = n.target {
                    let ti = self.idx(t);
                    // the path taken when the generator is closed by
                    // `return()`: it ends in return_async (possibly after
                    // closing iterators and running finally blocks)
                    let body: Vec<Op> = (i + 2..ti).filter_map(|k| self.op_at(k)).collect();
                    if body.last() == Some(&Op::ReturnAsync) && !body[..body.len() - 1].contains(&Op::ReturnAsync) {
                        self.push(st, e);
                        return Flow::Goto(ti);
                    }
                }
            }
        }
        self.push(st, e);
        let m = self.mk(Mk::Done);
        self.push(st, m);
        Flow::Next
    }
}

pub fn index_expr(obj: Expr, prop: Expr) -> Expr {
    match prop {
        Expr::Str(s) if s.is_well_formed() && super::names::is_identifier_name(&s.to_string_lossy()) => member(obj, s),
        p => Expr::Index { obj: Box::new(obj), index: Box::new(p), optional: false },
    }
}

fn computed_key(k: Expr) -> PropKey {
    match k {
        // (`__proto__: x` sets the prototype)
        Expr::Str(s) if !s.eq_str("__proto__") => PropKey::Name(s),
        Expr::Num(n) if n >= 0.0 && n.fract() == 0.0 && n < 1e15 => {
            PropKey::Name(JsString::from_str(&(n as u64).to_string()))
        }
        k => PropKey::Computed(Box::new(k)),
    }
}

/// The name of a private member without the mark of its getter or setter.
fn bare(name: &str) -> &str {
    name.split('<').next().unwrap_or(name)
}

fn private_name(e: &Expr) -> String {
    match e {
        Expr::Id(n) | Expr::Raw(n) => bare(n.trim_start_matches('#')).to_string(),
        _ => "private".into(),
    }
}

/// A variable or a property that can be read twice without calling anything.
pub fn is_simple_place(t: &Expr) -> bool {
    match t {
        Expr::Id(_) => true,
        Expr::Member { obj, .. } => matches!(**obj, Expr::Id(_) | Expr::This),
        Expr::Index { obj, index, .. } => matches!(**obj, Expr::Id(_) | Expr::This) && index.is_pure(),
        Expr::Private { obj, .. } => matches!(**obj, Expr::Id(_) | Expr::This),
        _ => false,
    }
}

/// `x = x op y` -> (`op`, y).  `updates`: the value comes from this very
/// place, whose object and key were evaluated once.
fn compound(target: &Option<Expr>, value: Expr, updates: bool) -> (&'static str, Expr) {
    let Some(t) = target else { return ("", value) };
    if !is_simple_place(t) && !updates {
        return ("", value);
    }
    match value {
        Expr::Bin(op, l, r) if *l == *t => {
            let s = match op {
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Mod => "%",
                BinOp::Pow => "**",
                BinOp::Shl => "<<",
                BinOp::Sar => ">>",
                BinOp::Shr => ">>>",
                BinOp::BitAnd => "&",
                BinOp::BitOr => "|",
                BinOp::BitXor => "^",
                _ => return ("", Expr::Bin(op, l, r)),
            };
            (s, *r)
        }
        v => ("", v),
    }
}

fn regexp_flags(bc: &JsString, wide: bool) -> String {
    // The first byte of the compiled regexp, or its first two (`wide`): the
    // second one holds only 'v'.
    let unit = |i: usize| bc.units.get(i).map_or(0, |&u| u32::from(u) & 0xff);
    let flags = unit(0) | if wide { unit(1) << 8 } else { 0 };
    let mut s = String::new();
    for (bit, c) in [(64, 'd'), (1, 'g'), (2, 'i'), (4, 'm'), (8, 's'), (16, 'u'), (256, 'v'), (32, 'y')] {
        if flags & bit != 0 {
            s.push(c);
        }
    }
    s
}

/// Identifiers bound by a pattern.
pub fn pattern_names(p: &Pattern) -> Vec<String> {
    let mut v = Vec::new();
    fn walk(p: &Pattern, v: &mut Vec<String>) {
        match p {
            Pattern::Target(t) => {
                if let Expr::Id(n) = &**t {
                    v.push(n.clone());
                }
            }
            Pattern::Array(els, rest) => {
                for e in els.iter().flatten() {
                    walk(&e.pat, v);
                }
                if let Some(r) = rest {
                    walk(r, v);
                }
            }
            Pattern::Object(props, rest) => {
                for (_, e) in props {
                    walk(&e.pat, v);
                }
                if let Some(r) = rest {
                    walk(r, v);
                }
            }
        }
    }
    walk(p, &mut v);
    v
}

/// The variables and members an expression assigns or updates.
fn written_targets(e: &Expr) -> Vec<Expr> {
    let mut v = Vec::new();
    super::passes::visit_expr(e, &mut |x| match x {
        Expr::Assign(_, p, _) => {
            if let Pattern::Target(t) = &**p {
                v.push((**t).clone());
            }
        }
        Expr::Update { arg, .. } => v.push((**arg).clone()),
        _ => {}
    });
    v
}

/// Does the expression do something that may change state other than the
/// variables it assigns (calls, `new`, member writes, `await`...)?
fn opaque_effect(e: &Expr) -> bool {
    let mut hit = false;
    super::passes::visit_expr(e, &mut |x| {
        hit |= match x {
            Expr::Call { .. }
            | Expr::New(..)
            | Expr::SuperCall(_)
            | Expr::Tagged(..)
            | Expr::Await(_)
            | Expr::Yield(..)
            | Expr::DynImport(_)
            | Expr::Raw(_)
            | Expr::Unary(UnOp::Delete, _) => true,
            Expr::Assign(_, p, _) => !matches!(&**p, Pattern::Target(t) if matches!(**t, Expr::Id(_))),
            Expr::Update { arg, .. } => !matches!(**arg, Expr::Id(_)),
            _ => false,
        }
    });
    hit
}

/// Does `e` mention `target`?
fn reads(e: &Expr, target: &Expr) -> bool {
    let mut hit = false;
    super::passes::visit_expr(e, &mut |x| hit |= x == target);
    hit
}

/// Is `x` what `target` holds?  A variable just assigned stays on the stack
/// for its next use: `(c = f(), c++)`.
fn holds(x: &Expr, target: &Expr) -> bool {
    // (`++c` holds the new value)
    *x == *target
        || matches!((x, target), (Expr::Update { prefix: true, arg, .. }, Expr::Id(_)) if **arg == *target)
        || matches!((x, target), (Expr::Assign(_, p, _), Expr::Id(_)) if matches!(&**p, Pattern::Target(t) if **t == *target))
}

/// `target++` and the like, after the assignment `x` may be.
fn update(x: Expr, target: Expr, inc: bool, prefix: bool) -> Expr {
    let first = (x != target).then_some(x);
    let step = Expr::Update { inc, prefix, arg: Box::new(target) };
    match first {
        Some(x) => Expr::Seq(vec![x, step]),
        None => step,
    }
}

/// `x`, or `typeof x`.
fn is_read(e: &Expr) -> bool {
    match e {
        Expr::Unary(UnOp::Typeof, x) => matches!(**x, Expr::Id(_) | Expr::This),
        e => matches!(e, Expr::Id(_) | Expr::This),
    }
}
