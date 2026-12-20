//! Per-function driver: nested closures, parameters, classes.

use super::ast::*;
use super::engine::*;
use crate::bytecode::opcodes::Op;
use crate::bytecode::value::{Function, Program, Value};

/// Result of decompiling one function.
pub struct FuncOut {
    pub def: FuncDef,
    pub warnings: Vec<String>,
    /// Global declarations (scripts only).
    pub globals: Vec<(String, Option<DeclKind>)>,
    pub declared_globals: std::collections::HashSet<String>,
}

pub fn decompile_function(prog: &Program, f: &Function, parent: Option<&Env>, role: Role, depth: usize) -> FuncOut {
    let mut eng = Eng::new(prog, f, parent, role);
    eng.nest = depth;
    let n = eng.code.insns.len();
    let mut body = Vec::new();
    if depth > 200 {
        body.push(Stmt::Comment("function nested too deeply".into()));
    } else {
        let _ = eng.region(0, n, Vec::new(), &mut body);
    }
    let mut params = eng.params();
    super::passes::function_body(&mut eng, &mut params, &mut body);
    let name = eng.own_name();
    let style = match role {
        Role::ClassCtor { .. } => FuncStyle::ClassConstructor,
        _ => FuncStyle::Normal,
    };
    let def = FuncDef { name, params, body, is_async: f.is_async(), is_generator: f.is_generator(), style };
    FuncOut { def, warnings: eng.warnings, globals: eng.globals, declared_globals: eng.declared_globals }
}

impl<'a> Eng<'a> {
    /// Name to print for a function expression: only when the function
    /// can refer to itself by it.
    pub(crate) fn own_name(&self) -> Option<String> {
        let has_self_binding =
            self.f.vardefs.iter().any(|vd| vd.var_kind == 4) || self.f.closure_vars.iter().any(|cv| cv.var_kind == 4);
        if has_self_binding {
            self.env.func_name.clone()
        } else {
            None
        }
    }

    /// Parameter list (names; defaults and patterns are recovered later).
    fn params(&self) -> Vec<Param> {
        (0..self.arg_count())
            .map(|i| Param {
                pat: Pattern::Target(Box::new(Expr::Id(
                    self.env.vardef_names.get(i).cloned().unwrap_or_else(|| format!("_arg{i}")),
                ))),
                default: None,
                rest: false,
            })
            .collect()
    }

    pub fn store_func(&mut self, f: FuncDef) -> usize {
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
        if role == Role::Nested && self.is_arrow(func) {
            def.style = FuncStyle::Arrow;
            def.name = None;
        } else if fl.need_home_object && def.style == FuncStyle::Normal {
            // uses `super`: a method, even when no class or object literal
            // around it is left (functions recovered from memory)
            def.style = FuncStyle::Method;
        }
        let e = Expr::Func(Box::new(def));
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
        let cb = self.classes[c].clone();
        let mut members = cb.members.clone();
        let mut fields = Vec::new();
        if let Some(k) = cb.fields_init {
            fields.extend(fields_from(&self.funcs[k].body, false));
        }
        for &k in &cb.static_init {
            fields.extend(fields_from(&self.funcs[k].body, true));
        }
        // fields first (instance, then static), as written in most code
        let mut all = fields;
        all.append(&mut members);
        let ctor = cb.ctor.map(|k| self.funcs[k].clone()).and_then(|mut f| {
            f.name = None;
            f.style = FuncStyle::ClassConstructor;
            if is_default_ctor(&f, cb.derived) {
                None
            } else {
                Some(Box::new(f))
            }
        });
        ClassDef { name: cb.name.clone(), extends: cb.extends.clone().map(Box::new), constructor: ctor, members: all }
    }
}

/// Class fields (and static blocks) from the body of a field
/// initialiser function.
fn fields_from(body: &[Stmt], is_static: bool) -> Vec<ClassMember> {
    let mut v = Vec::new();
    let mut block: Vec<Stmt> = Vec::new();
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
                flush(&mut block, &mut v);
                let init = if val == Expr::Undefined { None } else { Some(val) };
                v.push(ClassMember { is_static, key, kind: ClassMemberKind::Field(init) });
            }
            None => match s {
                Stmt::Return(None) => {}
                // a static block is compiled as a closure called on the class
                Stmt::Expr(Expr::Call { callee, args, .. })
                    if matches!(args.as_slice(), [Expr::This])
                        && matches!(&**callee, Expr::Member { obj, name, .. }
                            if name.eq_str("call") && matches!(&**obj, Expr::Func(f) if f.params.is_empty())) =>
                {
                    if let Expr::Member { obj, .. } = &**callee {
                        if let Expr::Func(f) = &**obj {
                            block.extend(f.body.iter().cloned());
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
