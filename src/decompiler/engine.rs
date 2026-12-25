//! Symbolic execution of a function's byte code.
//!
//! The engine walks the instructions with a symbolic operand stack whose
//! entries are expressions.  Statements are produced when a value is
//! stored or dropped; control flow is rebuilt by `control.rs`.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use super::ast::*;
use super::names::{is_identifier_name, sanitize, sanitize_global};
use crate::bytecode::insn::{Code, Insn};
use crate::bytecode::opcodes::Op;
use crate::bytecode::value::{Function, Program, Value, ATOM_TAG_INT};
use crate::bytecode::JsString;

/// One entry of the symbolic stack.  Copies made by `dup`-like
/// instructions share the `id`, which lets the engine recognise values that
/// are used twice (conditions of `&&`, assignment results, ...).
#[derive(Clone, Debug)]
pub struct SVal {
    pub e: Expr,
    pub id: u32,
}

pub type Stack = Vec<SVal>;

/// Key under which a destructuring element is read.
#[derive(Clone, Debug)]
pub enum PatSlot {
    Key(PropKey),
    Index(usize),
    Rest,
}

/// Internal stack markers.
#[derive(Clone, Debug)]
pub enum Mk {
    CatchOffset,
    RetAddr,
    /// One of the three for-of iterator slots.
    IterSlot,
    ForInEnum,
    Done,
    /// Spread position counter of an array literal.
    ArrIdx,
    ClassCtor(usize),
    ClassProto(usize),
    HomeObject,
    /// `obj.#x` whose getter (or setter: true) is about to be called.
    Accessor(Box<Expr>, bool),
    ActiveFunc,
    SuperCtor,
    /// First half of a reference (`make_*_ref`).
    Ref(Box<Expr>),
    RefProp,
    /// Value produced by `for (... in/of ...)` (index into `loop_bind`).
    IterValue(usize),
    /// Destructuring source being taken apart.
    PatSrc(usize),
    PatArr(usize),
    PatValue(usize, PatSlot),
    PatRestObj(usize),
    PatRestArr(usize),
    /// `post_inc`/`post_dec`: old value and new value.
    PostOld(u32, Box<Expr>),
    PostNew(u32, Box<Expr>, bool),
    /// `inc`/`dec` result.
    IncOf(Box<Expr>, bool),
    /// Script completion value.
    RetVal,
}

#[derive(Clone, Debug, Default)]
pub struct PatBuild {
    pub is_array: bool,
    pub source: Option<SVal>,
    pub parent: Option<(usize, PatSlot, Option<Expr>)>,
    pub props: Vec<(PropKey, PatElem)>,
    pub elems: Vec<Option<PatElem>>,
    pub rest: Option<Pattern>,
    pub next_index: usize,
    /// Declaration kinds needed by the targets (None: plain assignment).
    pub decls: Vec<Option<DeclKind>>,
    /// The targets to declare.
    pub fresh: Vec<Expr>,
}

/// The computed key of a field, which the compiler keeps in a variable for
/// the function that makes the fields.
#[derive(Clone, Debug)]
pub struct FieldKey {
    pub variable: String,
    pub key: Expr,
    /// The number of methods before it: keys are evaluated in order.
    pub before: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ClassBuild {
    pub name: Option<String>,
    pub extends: Option<Expr>,
    pub ctor: Option<usize>,
    pub members: Vec<ClassMember>,
    pub field_keys: Vec<FieldKey>,
    pub fields_init: Option<usize>,
    pub static_init: Vec<usize>,
    pub derived: bool,
}

/// Enclosing breakable statement.
#[derive(Clone, Debug)]
pub struct Brk {
    pub break_pc: Option<u32>,
    pub cont_pc: Option<u32>,
    pub label: Option<String>,
    pub used_label: bool,
    pub is_loop: bool,
    /// A labeled block, which only a `break` with its label leaves.
    pub block: bool,
    /// The header of a do-while loop: a jump to it from the body is a
    /// `continue` only in the loop's `while (true)` form (see
    /// `HEAD_CONTINUE`).
    pub head_pc: Option<u32>,
    /// Where the rounds of a loop that renews its variables end (see
    /// [`Eng::renewed`]).  A `continue` goes to `cont_pc`, after that.
    pub round_pc: Option<u32>,
}

/// Label prefix of a `continue` to a do-while loop's header, rewritten when
/// the loop takes its `while (true)` form.
pub const HEAD_CONTINUE: &str = "\u{1}";

/// Label of a `continue` of the program in a loop that renews its variables
/// (without functions made there, or in another engine, it is like the end of
/// the round; QuickJS does not renew them after a `continue`).
pub const OWN_CONTINUE: &str = "\u{2}";

/// Label prefix of the `continue` that stands for the end of a round of an
/// outer loop: its variables are renewed there.
pub const ROUND_END: &str = "\u{3}";

/// Where a variable lives.
#[derive(Clone, Debug, PartialEq)]
pub enum Var {
    /// Index into `vardefs` (arguments first).
    Local(usize),
    Closure(usize),
    Global(u32),
}

/// Naming environment of a function, inherited by nested functions.
#[derive(Clone, Debug, Default)]
pub struct Env {
    pub vardef_names: Vec<String>,
    pub closure_names: Vec<String>,
    pub func_name: Option<String>,
    pub arg_count: usize,
}

/// Role of the function being decompiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Script,
    Module,
    Nested,
    ClassCtor { derived: bool },
}

pub struct Eng<'a> {
    pub prog: &'a Program,
    pub f: &'a Function,
    pub code: Code,
    pub depth: Vec<i32>,
    pub jump_srcs: Vec<Vec<usize>>,
    pub env: Env,
    pub parent: Option<&'a Env>,
    pub role: Role,
    pub internals: Vec<Mk>,
    next_id: u32,
    pub consumed: HashSet<u32>,
    /// The instructions that end a round (see [`Eng::renewed`]).
    pub rounds: HashSet<usize>,
    /// Jumps that `threaded_operand` made part of a value.
    pub threaded: HashSet<usize>,
    pub ctxs: Vec<Brk>,
    pub active_loops: Vec<usize>,
    pub pure_depth: u32,
    /// Stack depth on entry to the region being decompiled: the values
    /// below it belong to an enclosing region.
    pub stack_base: usize,
    /// The last value that the statements being read around the current
    /// instruction (loops over values, `try`) keep on the stack: its place
    /// and identity.
    pub frames: Vec<(usize, u32)>,
    /// The last instruction left an effect in the middle of an expression.
    pub inside: bool,
    /// Effects wait for the value that follows them in an expression.
    pub holding: bool,
    /// The value tested by this conditional jump and kept on the stack.
    pub tested: Option<u32>,
    /// Objects and keys read while a copy stays on the stack (`note_read`).
    pub places: std::collections::HashSet<u32>,
    /// The store being done goes to such a place.
    pub updates: bool,
    /// The last store to a place that is not simple, and whether it updated it.
    pub last_store: Option<(Expr, bool)>,
    /// `cond_chain` may take operands with statements (`a || (x(), b)`).
    pub seq_operands: bool,
    /// Targets of the unstructured jumps emitted so far.
    pub gotos: Vec<u32>,
    /// The same, with those of forms that were given up.
    pub wanted: Vec<u32>,
    /// Where labeled blocks may end.
    pub blocks: Vec<u32>,
    pub declared: Vec<bool>,
    /// Locals first assigned inside an expression: declared at the top.
    pub hoisted: Vec<usize>,
    /// Locals that hold the object of a `with`, and the last use of each.
    pub with_uses: std::collections::HashMap<i32, usize>,
    /// Those of the `with` statements around the current code.
    pub in_with: Vec<Expr>,
    /// Temporaries that stand for an expression without effects.
    pub copies: Vec<(String, Expr)>,
    pub classes: Vec<Rc<ClassBuild>>,
    pub pats: Vec<PatBuild>,
    pub loop_bind: Vec<Option<ForBinding>>,
    pub label_count: u32,
    pub tmp_count: u32,
    /// Global declarations of a script: (name, kind) in order.
    pub globals: Vec<(String, Option<DeclKind>)>,
    pub declared_globals: HashSet<String>,
    /// Constant pool functions already decompiled (memo for methods).
    pub warnings: Vec<String>,
    /// Number of places where the output may not do what the code does.
    pub trouble: usize,
    /// Number of statements that do the same as those of the script, but are
    /// others.
    pub unlike: usize,
    /// The instructions that were read: see `left_out`.
    pub read: Vec<bool>,
    /// Instruction being decompiled (for warnings).
    pub cur: usize,
    pub uses_tmp: Vec<String>,
    /// Natural exits of the regions being decompiled: (end index, pc).
    pub exits: Vec<(usize, u32)>,
    /// Decompiled helper functions (constructors, field initialisers).
    pub funcs: Vec<Shared<FuncDef>>,
    pub closure_cache: std::collections::HashMap<usize, Expr>,
    /// Distinguish unused, single-use and shared constant pool slots.
    pub(super) pool_uses: Vec<u8>,
    /// Function nesting depth.
    pub nest: usize,
    /// Region nesting depth and work budget (protection against
    /// adversarial input).
    pub rdepth: usize,
    pub steps: u64,
    /// The array literal last found free of effects: its value id and the
    /// number of elements looked at (see `Eng::is_pure`).
    pub(super) pure_array: Cell<Option<(u32, usize)>>,
    /// Method closures bound to a class: value id -> (class, is static).
    pub home_of: std::collections::HashMap<u32, (usize, bool)>,
    /// Checked local reads between the scope entry and the initializer.
    pub(super) tdz_reads: HashSet<i32>,
}

pub fn sval_ids_contains(st: &Stack, id: u32) -> bool {
    st.iter().any(|v| v.id == id)
}

impl<'a> Eng<'a> {
    pub fn new(prog: &'a Program, f: &'a Function, mut code: Code, parent: Option<&'a Env>, role: Role) -> Self {
        rewrite_delete_optional(&mut code);
        rewrite_returned_updates(&mut code);
        rewrite_value_tests(&mut code);
        rewrite_moved_sources(&mut code);
        rewrite_yields(&mut code);
        let n = code.insns.len();
        let mut jump_srcs = vec![Vec::new(); n + 1];
        let mut uninitialized = HashSet::new();
        let mut tdz_reads = HashSet::new();
        let mut pool_uses = vec![0u8; f.cpool.len()];
        for (i, ins) in code.insns.iter().enumerate() {
            match ins.op {
                Op::Fclosure | Op::PushConst => {
                    if let Some(count) = pool_uses.get_mut(ins.arg as usize) {
                        *count = count.saturating_add(1);
                    }
                }
                Op::SetLocUninitialized => {
                    uninitialized.insert(ins.arg);
                }
                Op::PutLoc | Op::SetLoc | Op::PutLocCheckInit => {
                    uninitialized.remove(&ins.arg);
                }
                Op::GetLocCheck if uninitialized.contains(&ins.arg) => {
                    tdz_reads.insert(ins.arg);
                }
                _ => {}
            }
            if let Some(t) = ins.target {
                let ti = code.index_of(t);
                if ti <= n {
                    jump_srcs[ti].push(i);
                }
            }
        }
        let with_uses = with_objects(f, &code, prog.big_endian);
        let read = vec![false; code.insns.len()];
        let mut e = Eng {
            prog,
            f,
            code,
            depth: Vec::new(),
            jump_srcs,
            pool_uses,
            tdz_reads,
            env: Env::default(),
            parent,
            role,
            internals: Vec::new(),
            next_id: 1,
            consumed: HashSet::new(),
            rounds: HashSet::new(),
            threaded: HashSet::new(),
            ctxs: Vec::new(),
            active_loops: Vec::new(),
            pure_depth: 0,
            stack_base: 0,
            frames: Vec::new(),
            inside: false,
            holding: false,
            tested: None,
            places: Default::default(),
            updates: false,
            last_store: None,
            seq_operands: false,
            gotos: Vec::new(),
            wanted: Vec::new(),
            blocks: Vec::new(),
            declared: vec![false; f.vardefs.len()],
            hoisted: Vec::new(),
            with_uses,
            in_with: Vec::new(),
            copies: Vec::new(),
            classes: Vec::new(),
            pats: Vec::new(),
            loop_bind: Vec::new(),
            label_count: 0,
            tmp_count: 0,
            globals: Vec::new(),
            declared_globals: HashSet::new(),
            warnings: Vec::new(),
            trouble: 0,
            unlike: 0,
            read,
            cur: 0,
            uses_tmp: Vec::new(),
            exits: Vec::new(),
            funcs: Vec::new(),
            closure_cache: std::collections::HashMap::new(),
            nest: 0,
            rdepth: 0,
            steps: 0,
            pure_array: Cell::new(None),
            home_of: std::collections::HashMap::new(),
        };
        e.depth = e.compute_depth();
        e.rounds = (0..e.code.insns.len()).filter(|&c| e.renewed(c).is_some()).collect();
        e.env = e.build_env();
        e.declare_2026_globals();
        e
    }

    /// QuickJS 2026 declares the globals of a script as closure variables
    /// (QuickJS 2024 ran `define_var` first): declare them the same way.
    /// Function declarations come with their `define_func`.
    fn declare_2026_globals(&mut self) {
        use crate::bytecode::value::CLOSURE_GLOBAL_DECL;
        if self.f.dialect.era() != crate::bytecode::opcodes::Era::Q2026 {
            return;
        }
        for cv in &self.f.closure_vars {
            if cv.closure_type != CLOSURE_GLOBAL_DECL || cv.var_kind == crate::bytecode::insn::VAR_GLOBAL_FUNCTION_DECL
            {
                continue;
            }
            let name = self.global_name(cv.name);
            let kind = if !cv.is_lexical {
                DeclKind::Var
            } else if cv.is_const {
                DeclKind::Const
            } else {
                DeclKind::Let
            };
            if !self.globals.iter().any(|(n, _)| *n == name) {
                self.globals.push((name, Some(kind)));
            }
        }
    }

    // ------------------------------------------------------------ names --

    fn build_env(&self) -> Env {
        let atoms = &self.prog.atoms;
        let f = self.f;
        let mut names: Vec<String> = Vec::with_capacity(f.vardefs.len());
        let anonymous = is_stripped(f);
        // (up to 2020-09-06 there is no kind 4, the name of the function)
        let before_kind_4 = !anonymous && f.dialect.era() <= crate::bytecode::opcodes::Era::Q2020_09;
        for (i, vd) in f.vardefs.iter().enumerate() {
            let raw = if vd.name == 0 { String::new() } else { atoms.text(vd.name) };
            let n = match raw.as_str() {
                "" if vd.var_kind == 7 => format!("#_{}_{}<get>", f.index, i - f.arg_count as usize),
                "" if vd.var_kind == 8 => format!("#_{}_{}<set>", f.index, i - f.arg_count as usize),
                "" if anonymous => {
                    if i < f.arg_count as usize {
                        format!("_arg{}_{}", f.index, i)
                    } else {
                        format!("_v{}_{}", f.index, i - f.arg_count as usize)
                    }
                }
                "" => {
                    if i < f.arg_count as usize {
                        format!("_arg{i}")
                    } else {
                        format!("_v{i}")
                    }
                }
                "this"
                | "new.target"
                | "this.active_func"
                | "<home_object>"
                | "<ret>"
                | "arguments"
                | "<class_fields_init>"
                | "<brand>" => raw.clone(),
                // (`#x` alone could be a method)
                s if s.starts_with('#') && matches!(vd.var_kind + u8::from(before_kind_4), 7 | 9) => {
                    format!("{s}<get>")
                }
                s if s.starts_with('#') => raw.clone(),
                s => sanitize(s),
            };
            names.push(n);
        }
        // Names a local must not take: globals referenced here or in nested
        // functions (blocks are flattened, so a block-scoped local would
        // capture them) and the closure variables of this function.
        let mut taken: HashSet<String> = HashSet::new();
        referenced_globals(self.prog, f, &mut taken, 0);
        for cv in &f.closure_vars {
            let i = cv.var_idx as usize;
            let n = self.parent.and_then(|p| {
                if cv.is_local {
                    p.vardef_names.get(if cv.is_arg { i } else { p.arg_count + i }).cloned()
                } else {
                    p.closure_names.get(i).cloned()
                }
            });
            taken.insert(n.unwrap_or_else(|| sanitize(&atoms.text(cv.name))));
        }
        // The binding of its own name that a class sees must keep the class's
        // name.  Only the class is in its scope: it clashes with no other
        // variable.
        let mut class_atoms: HashSet<u32> = HashSet::new();
        for ins in &self.code.insns {
            if matches!(ins.op, Op::DefineClass | Op::DefineClassComputed) {
                taken.remove(&sanitize(&atoms.text(ins.atom)));
                class_atoms.insert(ins.atom);
            }
        }
        let mut class_binding = vec![false; names.len()];
        for ins in &self.code.insns {
            if ins.op == Op::SetLoc {
                let i = (f.arg_count as usize).saturating_add(ins.arg.max(0) as usize);
                if f.vardefs.get(i).is_some_and(|v| v.is_const && v.is_lexical && class_atoms.contains(&v.name)) {
                    class_binding[i] = true;
                }
            }
        }
        // Give distinct locals distinct names, except body copies of
        // parameter-scope bindings which alias them.
        let simple_params = f.flags.has_simple_parameter_list;
        let arg_count = f.arg_count as usize;
        let mut seen: Vec<(String, usize)> = Vec::new();
        for i in 0..names.len() {
            let n = names[i].clone();
            if class_binding[i]
                || n.starts_with('<')
                || n == "this"
                || n == "new.target"
                || n == "arguments"
                || n.starts_with('#')
                || n.contains('.')
            {
                continue;
            }
            let clash = taken.contains(&n) && i >= f.arg_count as usize && f.vardefs[i].scope_level > 0;
            if clash {
                let mut k = 1;
                let mut cand = format!("{n}${k}");
                while names.contains(&cand) || taken.contains(&cand) {
                    k += 1;
                    cand = format!("{n}${k}");
                }
                names[i] = cand.clone();
                seen.push((cand, i));
                continue;
            }
            if let Some(&(_, j)) = seen.iter().find(|(m, _)| *m == n) {
                let alias = !simple_params
                    && i >= arg_count
                    && f.vardefs[i].scope_level == 0
                    && !f.vardefs[i].is_lexical
                    && (j < arg_count || f.vardefs[j].scope_level > 0);
                if alias {
                    continue;
                }
                let mut k = 1;
                let mut cand = format!("{n}${k}");
                while names.contains(&cand) || taken.contains(&cand) {
                    k += 1;
                    cand = format!("{n}${k}");
                }
                // A TDZ ReferenceError exposes the binding's name. Prefer
                // renaming the earlier local when a nested binding shadows it.
                if j >= arg_count
                    && self.tdz_reads.contains(&((i - arg_count) as i32))
                    && !self.tdz_reads.contains(&((j - arg_count) as i32))
                {
                    names[j] = cand;
                    if let Some(entry) = seen.iter_mut().find(|(_, idx)| *idx == j) {
                        entry.1 = i;
                    }
                } else {
                    names[i] = cand;
                }
            } else {
                seen.push((n, i));
            }
        }
        let parent = self.parent;
        let closure_names = f
            .closure_vars
            .iter()
            .enumerate()
            .map(|(slot, cv)| {
                let from_parent = parent.and_then(|p| {
                    let i = cv.var_idx as usize;
                    if cv.is_local {
                        p.vardef_names.get(if cv.is_arg { i } else { p.arg_count + i }).cloned()
                    } else {
                        p.closure_names.get(i).cloned()
                    }
                });
                match from_parent {
                    Some(n) if !n.is_empty() => n,
                    // Stripped modules still distinguish their bindings by
                    // closure slot. Child functions inherit the chosen name.
                    _ if cv.name == 0 => {
                        let mut name = format!("_ref{}_{}", f.index, slot);
                        while taken.contains(&name) || names.contains(&name) {
                            name.push('_');
                        }
                        name
                    }
                    _ => {
                        let raw = atoms.text(cv.name);
                        match raw.as_str() {
                            "this"
                            | "new.target"
                            | "this.active_func"
                            | "<home_object>"
                            | "arguments"
                            | "<class_fields_init>"
                            | "<brand>" => raw,
                            s if s.starts_with('#') => raw,
                            s => sanitize(s),
                        }
                    }
                }
            })
            .collect();
        let func_name = if f.name == 0 { None } else { Some(sanitize(&atoms.text(f.name))) };
        Env { vardef_names: names, closure_names, func_name, arg_count }
    }

    pub fn arg_count(&self) -> usize {
        self.f.arg_count as usize
    }

    pub fn var_name(&self, v: &Var) -> String {
        match v {
            Var::Local(i) => self.env.vardef_names.get(*i).cloned().unwrap_or_else(|| {
                // as `params` names them
                if *i < self.arg_count() {
                    format!("_arg{i}")
                } else {
                    format!("_loc{i}")
                }
            }),
            Var::Closure(i) => self.env.closure_names.get(*i).cloned().unwrap_or_else(|| format!("_ref{i}")),
            Var::Global(a) => self.global_name(*a),
        }
    }

    pub fn global_name(&self, atom: u32) -> String {
        sanitize_global(&self.prog.atoms.text(atom))
    }

    pub fn atom_js(&self, atom: u32) -> JsString {
        self.prog.atoms.js(atom)
    }

    /// Expression that reads a variable.
    pub fn read_var(&mut self, v: &Var) -> Expr {
        let n = self.var_name(v);
        match n.as_str() {
            "this" => Expr::This,
            "new.target" => Expr::NewTarget,
            "this.active_func" => self.mk(Mk::ActiveFunc),
            "<home_object>" => self.mk(Mk::HomeObject),
            "<ret>" => self.mk(Mk::RetVal),
            "undefined" if matches!(v, Var::Global(_)) => Expr::Undefined,
            _ => Expr::Id(n),
        }
    }

    // ------------------------------------------------------- internals --

    pub fn mk(&mut self, m: Mk) -> Expr {
        self.internals.push(m);
        Expr::Internal((self.internals.len() - 1) as u32)
    }

    pub fn mk_of(&self, e: &Expr) -> Option<&Mk> {
        match e {
            Expr::Internal(k) => self.internals.get(*k as usize),
            _ => None,
        }
    }

    pub fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    pub fn sv(&mut self, e: Expr) -> SVal {
        let id = self.new_id();
        SVal { e, id }
    }

    pub fn push(&mut self, st: &mut Stack, e: Expr) {
        let v = self.sv(e);
        st.push(v);
    }

    pub fn pop(&mut self, st: &mut Stack) -> SVal {
        match st.pop() {
            Some(v) => v,
            None => {
                self.warn("stack underflow");
                SVal { e: Expr::Raw("undefined /* stack underflow */".into()), id: 0 }
            }
        }
    }

    pub fn warn(&mut self, msg: &str) {
        self.trouble += 1;
        if self.warnings.len() < 50 {
            let name = self.own_name().unwrap_or_else(|| "<anonymous>".into());
            let pc = self.code.insns.get(self.cur).map_or(0, |x| x.pc);
            self.warnings.push(format!("{msg} (in {name} at 0x{pc:04x})"));
        }
    }

    /// Convert internal markers that stand for values into expressions.
    pub fn val(&mut self, v: SVal) -> Expr {
        self.materialize(v.e)
    }

    pub fn materialize(&mut self, e: Expr) -> Expr {
        let Expr::Internal(k) = e else { return e };
        match self.internals.get(k as usize).cloned() {
            Some(Mk::PostOld(_, x)) => Expr::Unary(UnOp::Plus, x),
            Some(Mk::PostNew(_, x, inc)) | Some(Mk::IncOf(x, inc)) => Expr::Bin(
                if inc { BinOp::Add } else { BinOp::Sub },
                Box::new(Expr::Unary(UnOp::Plus, x)),
                Box::new(Expr::Num(1.0)),
            ),
            Some(Mk::ActiveFunc) => match &self.env.func_name {
                Some(n) => Expr::Id(n.clone()),
                None => Expr::Raw("/* active function */ undefined".into()),
            },
            Some(Mk::HomeObject) => Expr::Raw("/* home object */ undefined".into()),
            Some(Mk::SuperCtor) => Expr::Super,
            Some(Mk::ClassCtor(c)) => Expr::Class(Box::new(self.build_class(c))),
            Some(Mk::IterValue(_)) => Expr::Raw("/* loop value */ undefined".into()),
            Some(Mk::RetVal) => Expr::Undefined,
            _ => Expr::Internal(k),
        }
    }

    // --------------------------------------------------- stack depths --

    /// Values on the stack before each instruction (-1: not reached).
    ///
    /// `nip_catch` (a `return` out of `try` or `for of`) also discards what
    /// lies above the catch offset, such as the value of a `switch`: keep
    /// track of where those offsets are.
    fn compute_depth(&self) -> Vec<i32> {
        let n = self.code.insns.len();
        let mut depth = vec![-1i32; n + 1];
        if n == 0 {
            return depth;
        }
        let mut work = vec![(0usize, 0i32, Vec::<i32>::new())];
        while let Some((i, d, mut catches)) = work.pop() {
            if i > n || depth[i] != -1 {
                continue;
            }
            depth[i] = d;
            if i == n {
                continue;
            }
            let ins = &self.code.insns[i];
            let (pop, push) = stack_effect(ins);
            let mut after = (d - pop).max(0) + push;
            while catches.last().is_some_and(|&c| c >= d) {
                catches.pop();
            }
            match (ins.op, catches.last_mut()) {
                (Op::NipCatch, Some(c)) => after = *c + 1,
                // iter next catch ... ret -> ret iter next catch
                (Op::IteratorCloseReturn, Some(c)) => {
                    *c += 1;
                    after = *c + 1;
                }
                _ => {}
            }
            if let Some(t) = ins.target {
                let ti = self.code.index_of(t);
                let td = match ins.op {
                    Op::Catch => d + 1,
                    Op::Gosub => d + 1,
                    Op::IfTrue | Op::IfFalse => d - 1,
                    Op::Goto => d,
                    Op::WithGetVar | Op::WithGetRef | Op::WithGetRefUndef | Op::WithMakeRef => after,
                    _ => after,
                };
                work.push((ti, td.max(0), catches.clone()));
            }
            let falls = !matches!(
                ins.op,
                Op::Goto
                    | Op::Return
                    | Op::ReturnUndef
                    | Op::ReturnAsync
                    | Op::Throw
                    | Op::ThrowError
                    | Op::Ret
                    | Op::TailCall
                    | Op::TailCallMethod
            );
            if falls {
                if matches!(ins.op, Op::Catch | Op::ForOfStart | Op::ForAwaitOfStart) {
                    catches.push(after - 1);
                }
                work.push((i + 1, after, catches));
            }
        }
        depth
    }

    pub fn insn(&self, i: usize) -> Option<&Insn> {
        self.code.insns.get(i)
    }

    pub fn op_at(&self, i: usize) -> Option<Op> {
        self.code.insns.get(i).map(|x| x.op)
    }

    pub fn pc(&self, i: usize) -> u32 {
        self.code.pc_of(i)
    }

    pub fn idx(&self, pc: u32) -> usize {
        self.code.index_of(pc)
    }

    /// Follow chains of unconditional jumps (and no-ops).
    pub fn resolve(&self, pc: u32) -> u32 {
        let mut pc = pc;
        for _ in 0..32 {
            let i = self.idx(pc);
            match self.code.insns.get(i) {
                Some(ins) if ins.pc == pc => match ins.op {
                    Op::Goto => match ins.target {
                        Some(t) if t != pc => pc = t,
                        _ => return pc,
                    },
                    // (the end of a round is not where `continue` goes)
                    Op::CloseLoc if self.rounds.contains(&i) && !self.rounds.contains(&(i + 1)) => return pc,
                    Op::Nop | Op::CloseLoc => pc = self.pc(i + 1),
                    _ => return pc,
                },
                _ => return pc,
            }
        }
        pc
    }

    /// Variables declared before a loop that renews them for each iteration
    /// (`for (let ...)` with closures): `close_loc` right before the update.
    /// With each, what the update stores, if there is an update.
    pub fn per_iteration(&self) -> Vec<(usize, Option<Vec<usize>>)> {
        let insns = &self.code.insns;
        let args = self.arg_count();
        let next_round = |c: usize| {
            let v = self.renewed(c)?;
            let b = (c..insns.len()).find(|&k| insns[k].target.is_some())?;
            let h = self.idx(insns[b].target?);
            // (without a test, the update is at the start and `goto` enters
            // the loop after it)
            let entry = h.checked_sub(1).map(|k| &insns[k]).filter(|x| x.op == Op::Goto);
            let body = entry.and_then(|x| x.target).map(|t| self.idx(t)).filter(|&k| k > h && k < c);
            let update: Vec<&Insn> = (insns[c..b].iter().chain(&insns[h..body.unwrap_or(h)]))
                .filter(|x| !matches!(x.op, Op::CloseLoc | Op::Nop))
                .collect();
            let stores = |x: &&&Insn| {
                matches!(
                    x.op,
                    Op::PutLoc | Op::SetLoc | Op::PutLocCheck | Op::SetLocCheck | Op::IncLoc | Op::DecLoc | Op::AddLoc
                )
            };
            let stored = || update.iter().filter(stores).map(|x| x.arg as usize + args).collect();
            Some((v + args, (!update.is_empty()).then(stored)))
        };
        (0..insns.len()).filter_map(next_round).collect()
    }

    /// The local that instruction `c` gives a new binding for the next round
    /// of a loop, if it does.
    pub fn renewed(&self, c: usize) -> Option<usize> {
        let insns = &self.code.insns;
        // (nothing leads there if every round ends in `continue`)
        if insns[c].op != Op::CloseLoc || self.depth[c] < 0 {
            return None;
        }
        let v = insns[c].arg;
        // (`return` leaves the loop there)
        let b = (c..insns.len()).find(|&k| insns[k].target.is_some() || insns[k].leaves())?;
        let h = insns[b].target.filter(|&t| t <= insns[c].pc).map(|t| self.idx(t))?;
        // (one of the body, a `catch` or a `for of` starts there: stores of
        // the script to a `let` check it first, but `set_loc_check` is a
        // `SetLoc` here too)
        let checked = insns.iter().any(|x| x.op == Op::SetLocUninitialized && x.arg == v);
        let starts = |op: Op| match op {
            Op::SetLocUninitialized | Op::PutLoc => true,
            Op::SetLoc => !checked,
            _ => false,
        };
        let own = insns[h..=b].iter().any(|x| starts(x.op) && x.arg == v);
        (!own).then_some(v as usize)
    }

    /// Does a loop give the variable `name` a new binding for each round?
    pub fn is_renewed(&self, name: &str) -> bool {
        let var = |&c: &usize| self.env.vardef_names.get(self.code.insns[c].arg as usize + self.arg_count());
        self.rounds.iter().any(|c| var(c).is_some_and(|n| n == name))
    }

    /// The instruction that ends the rounds of the loop with the header `h`
    /// and the back jump `b`, if it renews variables.
    pub fn round_end(&self, h: usize, b: usize) -> Option<usize> {
        // (a loop that ends with a nested one has the back jump of that)
        self.code.insns[b].target.filter(|&t| self.idx(t) <= h)?;
        let plain = |k: &usize| self.code.insns[*k].target.is_none();
        (h..b).rev().take_while(plain).find(|k| self.rounds.contains(k))
    }

    pub fn same_target(&self, a: u32, b: u32) -> bool {
        a == b || self.resolve(a) == self.resolve(b)
    }

    // ------------------------------------------------------- values --

    pub fn cpool_expr(&mut self, k: usize) -> Expr {
        let Some(v) = self.f.cpool.get(k) else {
            return Expr::Raw(format!("/* cpool[{k}] */ undefined"));
        };
        self.value_expr(v)
    }

    pub fn value_expr(&mut self, v: &Value) -> Expr {
        match v {
            Value::Null => Expr::Null,
            Value::Undefined => Expr::Undefined,
            Value::Bool(b) => Expr::Bool(*b),
            Value::Int32(i) => Expr::Num(*i as f64),
            Value::Float64(d) => Expr::Num(*d),
            Value::String(s) => Expr::Str(s.clone()),
            Value::BigNum { kind: crate::bytecode::value::BigKind::Int, digits } => {
                if let Some(d) = digits.strip_prefix('-') {
                    Expr::Unary(UnOp::Neg, Box::new(Expr::BigInt(d.to_string())))
                } else {
                    Expr::BigInt(digits.clone())
                }
            }
            Value::BigNum { digits, .. } => Expr::Raw(digits.clone()),
            Value::Array(items) => Expr::Array(items.iter().map(|x| Some(self.value_expr(x))).collect()),
            Value::Template { items, raw } => {
                let raw_strs: Vec<JsString> = match &**raw {
                    Value::Array(r) | Value::Template { items: r, .. } => r
                        .iter()
                        .map(|x| match x {
                            Value::String(s) => s.clone(),
                            _ => JsString::default(),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let cooked: Vec<Expr> = items.iter().map(|x| self.value_expr(x)).collect();
                // Represented as an array; the call site turns it into a
                // tagged template.
                Expr::Tagged(Box::new(Expr::Raw(TEMPLATE_OBJECT.into())), raw_strs, cooked)
            }
            Value::Object(props) => Expr::Object(
                props
                    .iter()
                    .map(|(k, x)| Prop::KeyValue(PropKey::Name(self.atom_js(*k)), self.value_expr(x)))
                    .collect(),
            ),
            Value::Function(_) => Expr::Raw("/* function */ undefined".into()),
            other => {
                Expr::Raw(format!("/* {} */ undefined", crate::disasm::format_value(&self.prog.atoms, other, 0, 2)))
            }
        }
    }

    pub fn atom_key(&self, atom: u32) -> PropKey {
        if atom & ATOM_TAG_INT != 0 {
            return PropKey::Name(JsString::from_str(&(atom & !ATOM_TAG_INT).to_string()));
        }
        PropKey::Name(self.atom_js(atom))
    }

    /// `obj.atom` / `obj["atom"]`.
    pub fn member_atom(&self, obj: Expr, atom: u32) -> Expr {
        if atom & ATOM_TAG_INT != 0 {
            return Expr::Index {
                obj: Box::new(obj),
                index: Box::new(Expr::Num((atom & !ATOM_TAG_INT) as f64)),
                optional: false,
            };
        }
        member(obj, self.atom_js(atom))
    }

    // --------------------------------------------------- statements --

    /// Emit an expression evaluated only for its side effects.
    pub fn emit_effect(&mut self, e: Expr, out: &mut Vec<Stmt>) {
        let e = self.materialize(e);
        match &e {
            Expr::Internal(_) => {}
            // (a read alone is seen to in `Drop`)
            _ if self.is_idle(&e) && (matches!(e, Expr::Id(_)) || !self.may_be_missing(&e)) => {}
            Expr::Seq(items) => {
                for x in items.clone() {
                    self.emit_effect(x, out);
                }
            }
            _ => out.push(Stmt::Expr(e)),
        }
    }

    /// Does the idle expression `e` read a global, which throws where there is
    /// none (`x === 2`, unlike `typeof x`)?
    pub fn may_be_missing(&self, e: &Expr) -> bool {
        match e {
            Expr::Id(n) => {
                let outer = self.env.closure_names.iter().position(|x| x == n);
                // (QuickJS 2026 has the globals there too)
                let bound = outer.is_some_and(|k| self.f.closure_vars.get(k).map_or(true, |cv| !cv.is_global()));
                let known = bound || self.declared_globals.contains(n) || self.uses_tmp.contains(n);
                !known && !self.env.vardef_names.contains(n)
            }
            Expr::Unary(UnOp::Not, x) => self.may_be_missing(x),
            Expr::Bin(_, a, b) => self.may_be_missing(a) || self.may_be_missing(b),
            Expr::Array(xs) => xs.iter().flatten().any(|x| self.may_be_missing(x)),
            _ => false,
        }
    }

    /// Does evaluating `e` do nothing at all?  Conversions can call the
    /// functions of the program.  (A read that may throw is seen to where
    /// its instruction is known, in `Drop`.)
    pub fn is_idle(&self, e: &Expr) -> bool {
        match e {
            Expr::Unary(UnOp::Typeof | UnOp::Not, x) => self.is_idle(x),
            // (`+1n` throws)
            Expr::Unary(op, x) => {
                x.is_literal() && e.is_pure() && !(*op == UnOp::Plus && matches!(**x, Expr::BigInt(_)))
            }
            Expr::Bin(_, a, b) => e.is_pure() && self.is_idle(a) && self.is_idle(b),
            Expr::Template(_, xs) => xs.iter().all(Expr::is_literal),
            Expr::Array(xs) => xs.iter().flatten().all(|x| self.is_idle(x)),
            e => e.is_pure(),
        }
    }

    pub fn new_label(&mut self) -> String {
        self.label_count += 1;
        format!("L{}", self.label_count)
    }

    pub fn new_tmp(&mut self) -> String {
        self.tmp_count += 1;
        let n = format!("_t{}", self.tmp_count);
        self.uses_tmp.push(n.clone());
        n
    }
}

/// `[x] = v` compiles to `goto A; X: ASSIGN; goto D; A: v; goto X; D:`.
/// When a branch leads there, its jump goes straight to A and the first goto
/// is gone if nothing else reached it (`if (c) return; [x] = v;`): the
/// assignment then lies before the target of the branch.  Put the code back
/// in the order it runs in, A before X.
fn rewrite_moved_sources(code: &mut Code) {
    let ends = |x: &crate::bytecode::insn::Insn| matches!(x.op, Op::Goto | Op::Ret) || x.leaves();
    let mut k = 0;
    // each round removes one instruction
    while k < code.insns.len() {
        let at = k;
        k += 1;
        let ins = &code.insns[at];
        let Some(x_pc) = ins.target.filter(|&t| ins.op == Op::Goto && t < ins.pc) else { continue };
        let x = code.index_of(x_pc);
        let mut head = code.insns[x..at].iter().map(|i| i.op);
        let first = match head.next() {
            Some(Op::Dup) => head.next(),
            op => op,
        };
        if !matches!(first, Some(Op::ForOfStart | Op::ToObject)) || x == 0 || !ends(&code.insns[x - 1]) {
            continue;
        }
        // where jumps from outside lead: only to A
        let (from, to) = (x_pc, code.insns[at].pc);
        let mut entries = code
            .insns
            .iter()
            .enumerate()
            .filter(|(s, _)| *s < x || *s > at)
            .filter_map(|(s, i)| i.target.filter(|t| (from..=to).contains(t)).map(|t| (s, t)));
        let Some((s0, a_pc)) = entries.next() else { continue };
        let mut others = s0 != x - 1;
        if !entries.all(|(s, t)| {
            others |= s != x - 1;
            t == a_pc
        }) || !others
            || a_pc == x_pc
        {
            continue;
        }
        let a = code.index_of(a_pc);
        if a >= at || !ends(&code.insns[a - 1]) {
            continue;
        }
        let (assign_len, source_len) = (a_pc - x_pc, code.pc_of(at + 1) - a_pc);
        let moved = |pc: u32| {
            if (x_pc..a_pc).contains(&pc) {
                pc + source_len
            } else if (a_pc..=to).contains(&pc) {
                pc - assign_len
            } else {
                pc
            }
        };
        for i in &mut code.insns {
            i.target = i.target.map(moved);
        }
        for i in &mut code.insns[x..=at] {
            i.pc = moved(i.pc);
        }
        code.insns[x..=at].rotate_left(a - x);
        // `goto X` now leads to the next instruction
        code.insns.remove(x + (at - a));
        // and so does `goto A`
        let (skip, next) = (code.insns[x - 1].pc, code.insns[x].pc);
        if code.insns[x - 1].op == Op::Goto && code.insns[x - 1].target == Some(next) {
            for i in &mut code.insns {
                i.target = i.target.map(|t| if t == skip { next } else { t });
            }
            code.insns.remove(x - 1);
        }
        k = x;
    }
}

/// `c ? (yield a) : b`: the jump over the code for `return()` goes on to the
/// end of the conditional.  Leave that code out:
///   `yield; if_false J; ...; return_async` -> `yield; drop; goto J`
fn rewrite_yields(code: &mut Code) {
    for i in 0..code.insns.len().saturating_sub(2) {
        let test = &code.insns[i + 1];
        if !matches!(code.insns[i].op, Op::Yield | Op::YieldStar) || test.op != Op::IfFalse {
            continue;
        }
        let Some(t) = test.target else { continue };
        let Some(r) = (i + 2..code.insns.len()).find(|&k| code.insns[k].op == Op::ReturnAsync) else { continue };
        if t <= code.pc_of(r + 1) {
            continue;
        }
        code.insns[i + 1].op = Op::Drop;
        for x in &mut code.insns[i + 1..=r] {
            x.target = None;
        }
        for x in &mut code.insns[i + 2..r] {
            x.op = Op::Nop;
        }
        code.insns[r].op = Op::Goto;
        code.insns[r].target = Some(t);
    }
}

/// `dup; if_true J; drop` where J is a conditional jump that only tests
/// the value (QuickJS's value form of `a || b` used as a condition): the
/// outcome of J is known on the jump, so jump straight past it (or to its
/// target) and drop neither copy.
fn rewrite_value_tests(code: &mut Code) {
    let n = code.insns.len();
    // a test that also joins the values of a `?:` (`goto J` from a branch)
    // keeps its value form: skipping it would jump into that value
    let goto_targets: HashSet<u32> = code.insns.iter().filter(|x| x.op == Op::Goto).filter_map(|x| x.target).collect();
    for _ in 0..4 {
        let mut changed = false;
        for k in 0..n.saturating_sub(2) {
            if code.insns[k].op != Op::Dup || code.insns[k + 2].op != Op::Drop {
                continue;
            }
            let jop = code.insns[k + 1].op;
            if !matches!(jop, Op::IfTrue | Op::IfFalse) {
                continue;
            }
            let Some(t) = code.insns[k + 1].target else { continue };
            let ti = code.index_of(t);
            if ti <= k + 2 || ti + 1 >= n || code.insns[ti].pc != t || goto_targets.contains(&t) {
                continue;
            }
            let cop = code.insns[ti].op;
            let Some(x) = code.insns[ti].target.filter(|_| matches!(cop, Op::IfTrue | Op::IfFalse)) else { continue };
            // the value is truthy on the jump of if_true, falsy on if_false
            let truthy = jop == Op::IfTrue;
            let taken = (cop == Op::IfTrue) == truthy;
            let dest = if taken { x } else { code.pc_of(ti + 1) };
            code.insns[k].op = Op::Nop;
            code.insns[k + 1].target = Some(dest);
            code.insns[k + 2].op = Op::Nop;
            skip_goto(code, k + 1);
            changed = true;
        }
        if !changed {
            break;
        }
    }
}

/// `if_true T; goto E; <dead code>; T:` -> `if_false E; T:`
/// (`(a || (0 && b)) ? c : d`).
fn skip_goto(code: &mut Code, test: usize) {
    let Some(to) = code.insns[test].target.map(|t| code.index_of(t)) else { return };
    let Some(skip) = (test + 1..to).find(|&k| code.insns[k].op != Op::Nop) else { return };
    let (pc, end) = (code.pc_of(skip), code.pc_of(to));
    let entered = |i: &Insn| i.target.is_some_and(|t| t >= pc && t < end) && !(i.pc >= pc && i.pc < end);
    if code.insns[skip].op != Op::Goto || code.insns.iter().any(entered) {
        return;
    }
    code.insns[test].target = code.insns[skip].target;
    code.insns[test].op = if code.insns[test].op == Op::IfTrue { Op::IfFalse } else { Op::IfTrue };
    for i in &mut code.insns[skip..to] {
        i.op = Op::Nop;
        i.target = None;
    }
}

/// `return o[k] ||= v` has a `return` for each outcome (`throw` and the end
/// of a function too):
///   put_array_el; return; E: nip; nip; return
/// Leave one, as when something follows.
fn rewrite_returned_updates(code: &mut Code) {
    use Op::{Goto, Nip, PutArrayEl, PutField, PutPrivateField, PutSuperValue, Return, ReturnUndef, Throw};
    for k in 1..code.insns.len() {
        let stored = matches!(code.insns[k - 1].op, PutField | PutArrayEl | PutPrivateField | PutSuperValue);
        let last = code.insns[k].op;
        if !matches!(last, Return | ReturnUndef | Throw) || !stored {
            continue;
        }
        let nips = code.insns[k + 1..].iter().take_while(|i| i.op == Nip).count();
        let end = k + 1 + nips;
        if nips > 0 && code.insns.get(end).is_some_and(|i| i.op == last) {
            code.insns[k].op = Goto;
            code.insns[k].target = Some(code.pc_of(end));
        }
    }
}

/// `delete a?.b`: the short-circuit paths are `undefined; goto J` with
/// `J: drop; push_true`, the normal path `delete; goto J+2`.  Make the
/// short-circuit paths push `true` and jump past J so the usual
/// optional-chain recognition applies.
fn rewrite_delete_optional(code: &mut Code) {
    let n = code.insns.len();
    for k in 1..n {
        if code.insns[k].op != Op::Goto || code.insns[k - 1].op != Op::Undefined {
            continue;
        }
        let Some(t) = code.insns[k].target else { continue };
        let ti = code.index_of(t);
        if ti == 0 || ti + 2 > n || code.insns.get(ti).map(|x| x.pc) != Some(t) {
            continue;
        }
        let after = code.pc_of(ti + 2);
        // (each path takes the value to the same place, or returns it)
        let next = code.insns.get(ti + 2).map(|x| (x.op, x.target));
        if let (Op::Drop, Op::PushTrue, Some((op, to))) = (code.insns[ti].op, code.insns[ti + 1].op, next) {
            let same = (code.insns[ti - 1].op, code.insns[ti - 1].target) == (op, to);
            if same && matches!(op, Op::Return | Op::ReturnUndef | Op::Throw | Op::Goto) {
                code.insns[k - 1].op = Op::PushTrue;
                code.insns[k].op = op;
                code.insns[k].target = to;
                continue;
            }
        }
        if code.insns[ti].op == Op::Drop
            && code.insns[ti + 1].op == Op::PushTrue
            && code.insns[ti - 1].op == Op::Goto
            && code.insns[ti - 1].target == Some(after)
        {
            code.insns[k - 1].op = Op::PushTrue;
            code.insns[k].target = Some(after);
        }
    }
}

/// Were the names of the variables removed from `f`?  Some may be known again.
pub fn is_stripped(f: &Function) -> bool {
    !f.flags.has_debug || f.vardefs.iter().all(|v| v.name == 0)
}

/// Does `f`, or a function in it, look names up in its closure variable `n`?
fn looks_in(f: &Function, n: usize, be: bool, depth: usize) -> bool {
    let looks = |w: &[crate::bytecode::insn::Insn]| {
        w[0].op == Op::GetVarRef && w[0].arg as usize == n && super::stripped::looks_up(w[1].op) && w[1].arg2 == 1
    };
    Code::of(f, be).insns.windows(2).any(looks)
        || depth < 16
            && f.cpool.iter().any(|v| match v {
                Value::Function(g) => {
                    let mut inner = g.closure_vars.iter().enumerate();
                    inner.any(|(k, cv)| !cv.is_local && cv.var_idx as usize == n && looks_in(g, k, be, depth + 1))
                }
                _ => false,
            })
}

/// The locals of `f` that hold the object of a `with`, and the last
/// instruction that uses each: a lookup, or a function that makes them.
fn with_objects(f: &Function, code: &Code, be: bool) -> std::collections::HashMap<i32, usize> {
    let mut uses = std::collections::HashMap::new();
    let store =
        |w: &[crate::bytecode::insn::Insn]| w[0].op == Op::ToObject && matches!(w[1].op, Op::SetLoc | Op::PutLoc);
    let kept: HashSet<i32> = code.insns.windows(2).filter(|w| store(w)).map(|w| w[1].arg).collect();
    for (k, x) in code.insns.iter().enumerate() {
        let looks = matches!(
            x.op,
            Op::WithGetVar
                | Op::WithPutVar
                | Op::WithDeleteVar
                | Op::WithMakeRef
                | Op::WithGetRef
                | Op::WithGetRefUndef
        );
        if looks && x.arg2 == 1 && k > 0 && matches!(code.insns[k - 1].op, Op::GetLoc | Op::SetLoc) {
            let end = x.target.map_or(k, |t| code.index_of(t).saturating_sub(1));
            uses.insert(code.insns[k - 1].arg, end.max(k));
        }
    }
    for (k, x) in code.insns.iter().enumerate() {
        if let (Op::Fclosure, Some(Value::Function(child))) = (x.op, f.cpool.get(x.arg as usize)) {
            for (n, cv) in child.closure_vars.iter().enumerate().filter(|(_, cv)| cv.is_local && !cv.is_arg) {
                if let Some(last) = uses.get_mut(&cv.var_idx) {
                    *last = (*last).max(k);
                } else if kept.contains(&cv.var_idx) && looks_in(child, n, be, 0) {
                    uses.insert(cv.var_idx, k);
                }
            }
        }
    }
    uses
}

/// The names any function of the program assigns (globals, locals and
/// closure variables alike; renamed copies share the base name).  A name
/// outside the set, a `function` declaration nobody reassigns, keeps its
/// value across calls.
pub fn written_names(prog: &Program) -> &HashSet<String> {
    prog.written.get_or_init(|| {
        let mut set = HashSet::new();
        for f in prog.functions() {
            let code = Code::of(f, prog.big_endian);
            let args = f.arg_count as usize;
            for ins in &code.insns {
                let i = ins.arg.max(0) as usize;
                let atom = match ins.op {
                    Op::PutVar | Op::PutVarInit | Op::PutVarStrict | Op::MakeVarRef | Op::DeleteVar => Some(ins.atom),
                    Op::PutLoc | Op::SetLoc | Op::PutLocCheck | Op::PutLocCheckInit => {
                        f.vardefs.get(args + i).map(|v| v.name)
                    }
                    Op::PutArg | Op::SetArg => f.vardefs.get(i).map(|v| v.name),
                    Op::PutVarRef | Op::SetVarRef | Op::PutVarRefCheck | Op::PutVarRefCheckInit => {
                        f.closure_vars.get(i).map(|v| v.name)
                    }
                    _ => None,
                };
                if let Some(a) = atom {
                    let name = prog.atoms.text(a);
                    set.insert(sanitize_global(&name));
                    set.insert(sanitize(&name));
                }
            }
        }
        set
    })
}

/// Names of the global variables referenced by `f` and every function
/// nested in it.
pub fn referenced_globals(prog: &Program, f: &Function, out: &mut HashSet<String>, depth: usize) {
    if depth > 64 {
        return;
    }
    let code = Code::of(f, prog.big_endian);
    for ins in &code.insns {
        if matches!(
            ins.op,
            Op::GetVar
                | Op::GetVarUndef
                | Op::PutVar
                | Op::PutVarInit
                | Op::PutVarStrict
                | Op::DeleteVar
                | Op::MakeVarRef
                | Op::CheckVar
        ) {
            out.insert(sanitize_global(&prog.atoms.text(ins.atom)));
        }
    }
    for v in &f.cpool {
        if let Value::Function(child) = v {
            referenced_globals(prog, child, out, depth + 1);
        }
    }
}

pub fn member(obj: Expr, name: JsString) -> Expr {
    if name.is_well_formed() && is_identifier_name(&name.to_string_lossy()) {
        Expr::Member { obj: Box::new(obj), name, optional: false }
    } else {
        Expr::Index { obj: Box::new(obj), index: Box::new(Expr::Str(name)), optional: false }
    }
}

/// Stack effect (pop, push) of an instruction.
pub fn stack_effect(ins: &Insn) -> (i32, i32) {
    let info = ins.op.info();
    let mut pop = info.n_pop as i32;
    let push = info.n_push as i32;
    use crate::bytecode::opcodes::Fmt;
    match info.fmt {
        Fmt::npop | Fmt::npopx => pop += ins.arg,
        Fmt::npop_u16 => pop += ins.arg,
        _ => {}
    }
    if ins.op == Op::Call {
        // normalised call0..3 carry the argument count in `arg`
        pop = 1 + ins.arg;
    }
    (pop, push)
}
