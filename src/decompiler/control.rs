//! Control-flow reconstruction: regions, conditionals, loops, switch and
//! try statements.

use super::ast::*;
use super::engine::*;
use std::rc::Rc;

use super::exec::Flow;
use crate::bytecode::insn::Insn;
use crate::bytecode::opcodes::{Era, Op};
use crate::bytecode::Flavor;

/// A `case` test and the pc of its body.
type CaseTest = (Expr, u32);
/// Tests of a group, index after the group, pc when every test fails.
type CaseGroup = (Vec<CaseTest>, usize, u32);

const MAX_REGION_DEPTH: usize = 400;
const MAX_STEPS: u64 = 3_000_000;

/// Saved engine state for speculative decompilation.
#[derive(Clone)]
struct Snapshot {
    declared: Vec<bool>,
    declared_globals: std::collections::HashSet<String>,
    consumed: std::collections::HashSet<u32>,
    pats: Vec<PatBuild>,
    classes: Vec<Rc<ClassBuild>>,
    loop_bind: Vec<Option<ForBinding>>,
    ctxs: Vec<Brk>,
    label_count: u32,
    warnings: usize,
    funcs: usize,
    gotos: usize,
    hoisted: usize,
    trouble: usize,
    unlike: usize,
}

impl<'a> Eng<'a> {
    fn save(&self) -> Snapshot {
        Snapshot {
            declared: self.declared.clone(),
            declared_globals: self.declared_globals.clone(),
            consumed: self.consumed.clone(),
            pats: self.pats.clone(),
            classes: self.classes.clone(),
            loop_bind: self.loop_bind.clone(),
            ctxs: self.ctxs.clone(),
            label_count: self.label_count,
            warnings: self.warnings.len(),
            funcs: self.funcs.len(),
            gotos: self.gotos.len(),
            hoisted: self.hoisted.len(),
            trouble: self.trouble,
            unlike: self.unlike,
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.declared = s.declared;
        self.declared_globals = s.declared_globals;
        self.consumed = s.consumed;
        self.pats = s.pats;
        self.classes = s.classes;
        self.loop_bind = s.loop_bind;
        self.ctxs = s.ctxs;
        self.label_count = s.label_count;
        self.warnings.truncate(s.warnings);
        self.funcs.truncate(s.funcs);
        self.gotos.truncate(s.gotos);
        self.hoisted.truncate(s.hoisted);
        self.trouble = s.trouble;
        self.unlike = s.unlike;
        self.pure_array.set(None);
    }

    /// Run [start, end) without emitting statements; returns the stack at
    /// the end if the code is a pure expression computation.
    pub fn try_pure(&mut self, start: usize, end: usize, st: &Stack) -> Option<Stack> {
        let snap = self.save();
        self.pure_depth += 1;
        let mut scratch = Vec::new();
        let r = self.region(start, end, st.clone(), &mut scratch);
        self.pure_depth -= 1;
        match r {
            Some(s) if scratch.is_empty() => Some(s),
            _ => {
                self.restore(snap);
                None
            }
        }
    }

    /// Does the false target of a condition start the else value of a
    /// value-producing conditional (`c ? x : y` whose result stays on the
    /// stack)?  Only then may a condition operand carry side effects as a
    /// comma expression; otherwise nested statements read better.
    fn is_value_join(&self, target: u32) -> bool {
        let ti = self.idx(target);
        if ti == 0 || !self.code.insns.get(ti).is_some_and(|x| x.pc == target) {
            return false;
        }
        let prev = &self.code.insns[ti - 1];
        let Some(x) = prev.target.filter(|_| prev.op == Op::Goto) else { return false };
        let xi = self.idx(x);
        match (self.depth.get(xi), self.depth.get(ti)) {
            (Some(&dx), Some(&dt)) => dt >= 0 && dx == dt + 1,
            _ => false,
        }
    }

    /// These statements go into an expression: `var x = e` (a local's first
    /// assignment) becomes `x = e`, and `x` is declared at the top.
    fn hoist(&mut self, stmts: &mut Vec<Stmt>) {
        stmts.retain_mut(|s| {
            let Stmt::Decl(DeclKind::Var, ds) = s else { return true };
            let [(Pattern::Target(t), init)] = ds.as_mut_slice() else { return true };
            let Expr::Id(name) = &**t else { return true };
            let local = (self.arg_count()..self.declared.len())
                .find(|&i| self.declared[i] && self.env.vardef_names[i] == *name && !self.f.vardefs[i].is_lexical);
            match local {
                Some(i) => {
                    self.declared[i] = false;
                    self.hoisted.push(i);
                }
                None if self.role == Role::Script && self.declared_globals.remove(name) => {}
                None => return true,
            }
            let Some(e) = init.take() else { return false };
            *s = Stmt::Expr(Expr::Assign("", Box::new(Pattern::Target(t.clone())), Box::new(e)));
            true
        });
    }

    /// Like `try_pure`, but the code may have side effects, as long as they
    /// are expression statements (they become a comma expression).
    fn try_seq(&mut self, start: usize, end: usize, st: &Stack) -> Option<(Stack, Vec<Expr>)> {
        let snap = self.save();
        let mut scratch = Vec::new();
        let r = self.region(start, end, st.clone(), &mut scratch);
        self.hoist(&mut scratch);
        let ok = r
            .as_ref()
            .is_some_and(|s| s.len() == st.len() + 1 && s[..st.len()].iter().zip(st).all(|(a, b)| a.id == b.id))
            && scratch.iter().all(|x| matches!(x, Stmt::Expr(_)));
        if !ok {
            self.restore(snap);
            return None;
        }
        let exprs = scratch
            .into_iter()
            .filter_map(|x| match x {
                Stmt::Expr(e) => Some(e),
                _ => None,
            })
            .collect();
        Some((r?, exprs))
    }

    // ---------------------------------------------------------- region --

    /// Decompile instructions [start, end).  Returns the stack when control
    /// reaches `end`, `None` when every path leaves the region.
    pub fn region(&mut self, start: usize, end: usize, st: Stack, out: &mut Vec<Stmt>) -> Option<Stack> {
        if self.rdepth >= MAX_REGION_DEPTH || self.steps > MAX_STEPS {
            if self.steps <= MAX_STEPS + 1 {
                self.steps = MAX_STEPS + 2;
                self.warn("code too complex: output truncated");
            }
            out.push(Stmt::Comment("decompilation stopped: code too complex".into()));
            return None;
        }
        self.rdepth += 1;
        let r = self.region_inner(start, end, st, out);
        self.rdepth -= 1;
        r
    }

    fn region_inner(&mut self, start: usize, end: usize, st: Stack, out: &mut Vec<Stmt>) -> Option<Stack> {
        let base = std::mem::replace(&mut self.stack_base, st.len());
        let r = self.region_body(start, end, st, out);
        self.stack_base = base;
        r
    }

    fn region_body(&mut self, start: usize, end: usize, st: Stack, out: &mut Vec<Stmt>) -> Option<Stack> {
        let end = end.min(self.code.insns.len());
        // values inherited from the enclosing region are spilled there
        let inherited: Vec<u32> = st.iter().map(|v| v.id).collect();
        let mut st = st;
        let mut i = start;
        let mut guard = 0usize;
        let mut held: Vec<Held> = Vec::new();
        // where the labeled blocks opened here are in `out`
        let mut opened: Vec<usize> = Vec::new();

        let left = loop {
            guard += 1;
            self.steps += 1;
            if i >= end || guard > 200_000 || self.steps > MAX_STEPS {
                while held.last().is_some_and(|h| st.len() > h.height) {
                    if !self.join_held(&mut held, &mut st) {
                        break;
                    }
                }
                self.flush_held(&mut held, &mut st, out);
                break Some(st);
            }
            self.cur = i;
            // (the value of a `for of` round is taken off first)
            self.stack_base = self.stack_base.min(st.len());
            self.settle_held(i, end, &mut held, &mut st, out);
            let mut pending = self.impure_entries(&st, &inherited);
            let mut mark = out.len();
            self.inside = false;
            self.holding = !held.is_empty();
            self.tested = match (self.code.insns[i].is_cond_jump(), i.checked_sub(1).and_then(|p| self.op_at(p))) {
                (true, Some(Op::Dup)) => st.last().map(|v| v.id),
                (true, Some(Op::IsUndefinedOrNull)) if i > 1 && self.op_at(i - 2) == Some(Op::Dup) => {
                    st.iter().rev().nth(1).map(|v| v.id)
                }
                _ => None,
            };
            let tested = self.tested;
            // The test took a copy of the value (`x == null` in `x ?? y`),
            // which counts as used; the one below is still to come.
            if let Some(v) = st.iter().find(|v| Some(v.id) == tested && !inherited.contains(&v.id)) {
                if self.pure_depth == 0 && !pending.contains(&v.id) && !v.e.is_pure() {
                    pending.push(v.id);
                }
            }
            if let Some(t) = self.with_end(i, end) {
                self.with_block(i, t, &mut st, out);
                i = t;
                continue;
            }
            if held.is_empty() && pending.is_empty() {
                let own = st.iter().filter(|v| !inherited.contains(&v.id)).count();
                if let Some((t, pc)) = self.block_from(i, end, st.len(), own > 0) {
                    self.labeled_block((i, t), pc, &st, out, &mut opened);
                    i = t;
                    continue;
                }
            }
            // loops
            if !self.active_loops.contains(&i) {
                if let Some(b) = self.find_backedge(i, end) {
                    match self.do_loop(i, b, end, st.clone(), out) {
                        Some((next, mut s2)) => {
                            self.spill(&pending, mark, &mut s2, out);
                            st = s2;
                            i = next;
                            continue;
                        }
                        None => break None,
                    }
                }
            }
            // a value left on the stack across a `try` (the discriminant of
            // `switch (x) { default: try ... }`) is evaluated before it:
            // the try's regions would each evaluate it again
            if self.leaves_with_values(i, end) {
                let test = st.last().map(|v| v.id);
                let below: Vec<u32> =
                    pending.iter().copied().filter(|&id| Some(id) != tested && Some(id) != test).collect();
                self.spill_all(&below, &mut st, out);
                mark = out.len();
            }
            if self.code.insns[i].op == Op::Catch {
                self.spill_all(&pending, &mut st, out);
            }
            match self.is_outside(i, &st) {
                // a `break` that some order may show
                true if self.code.insns[i].op == Op::ReturnUndef => self.unlike += 1,
                true => self.trouble += 1,
                false => {}
            }
            let flow = match self.idiom(i, end, &mut st, out) {
                Some(f) => f,
                None => self.step(i, end, &mut st, out),
            };
            self.tested = tested;
            if !self.hold(&pending, mark, &mut held, &mut st, out) {
                let before = out.len();
                self.flush_held(&mut held, &mut st, out);
                self.spill(&pending, mark + out.len() - before, &mut st, out);
            }
            match flow {
                Flow::Next => i += 1,
                Flow::Goto(n) => {
                    if n <= i {
                        self.warn("backward jump in region");
                        i += 1;
                    } else {
                        i = n;
                    }
                }
                Flow::Stop => break None,
            }
        };
        for k in opened {
            let Some((Stmt::Labeled(_, s), next)) = out[k..].split_first() else { continue };
            let Stmt::Block(b) = &**s else { continue };
            let mut names = super::passes::block_names(b);
            names.extend(b.iter().filter_map(|s| match s {
                Stmt::Func(d) => d.name.clone(),
                _ => None,
            }));
            if !names.is_disjoint(&super::passes::used_ids(next)) {
                self.warn("a variable is used outside its block");
            }
        }
        left
    }

    /// Does the instruction at `i` act after the statement around it is left?
    /// Another order of the code can put there what follows the statement:
    /// written inside it, it would come before `finally` or the end of the
    /// iterator.
    fn is_outside(&self, i: usize, st: &Stack) -> bool {
        let Some(&(at, id)) = self.frames.last() else { return false };
        if st.get(at).is_some_and(|v| v.id == id) {
            return false;
        }
        // (a constant is the same on both sides, and so is `return`)
        !matches!(
            self.code.insns[i].op,
            Op::Undefined
                | Op::Null
                | Op::PushFalse
                | Op::PushTrue
                | Op::PushI32
                | Op::PushAtomValue
                | Op::Nop
                | Op::Goto
                | Op::Gosub
                | Op::Drop
                | Op::Nip
                | Op::NipCatch
                | Op::Rot3r
                | Op::Rot4l
                | Op::Rot5l
                | Op::Swap
                | Op::Await
                | Op::CloseLoc
                | Op::IteratorClose
                | Op::IteratorCloseReturn
                | Op::Return
                | Op::ReturnAsync
        )
    }

    /// [`Self::region_exit`] for the body of a statement that keeps values on
    /// the stack, the last of them below `above` others.
    fn region_in(
        &mut self,
        (start, end): (usize, usize),
        st: Stack,
        above: usize,
        exit_pc: u32,
        out: &mut Vec<Stmt>,
    ) -> Option<Stack> {
        let at = st.len() - 1 - above;
        self.frames.push((at, st[at].id));
        let r = self.region_exit(start, end, st, exit_pc, out);
        self.frames.pop();
        r
    }

    /// The end of a labeled block to open at `i` and where it leads: a target
    /// of `blocks`, if the code up to it is only entered at `i`.  `inside`:
    /// values of the statement at `i` are on the stack, and the block may not
    /// use them.
    fn block_from(&self, i: usize, end: usize, height: usize, inside: bool) -> Option<(usize, u32)> {
        if self.blocks.is_empty() || self.pure_depth > 0 {
            return None;
        }
        // a loop that starts here and goes on after the block is around it
        let back = if self.active_loops.contains(&i) { None } else { self.find_backedge(i, end) };
        let closed = |t: usize| {
            // the `finally` of a `try` around the block (`return` calls it),
            // not of one in it
            let around = |f: Option<u32>| {
                !(i..t).any(|k| {
                    let x = &self.code.insns[k];
                    x.op == Op::Gosub && x.target == f && self.op_at(k + 1) == Some(Op::Throw)
                })
            };
            (i..t).all(|k| {
                let x = &self.code.insns[k];
                // (a `try` or a `finally` must not go on after it)
                let after = x.target.is_some_and(|h| self.idx(h) >= t);
                !(after && (x.op == Op::Catch || x.op == Op::Gosub && !around(x.target)))
                    && (k == i || self.jump_srcs[k].iter().all(|&s| s < t && s >= i))
            })
        };
        // one that ends in an arm of an `if` is opened there
        let in_arm = |t: usize| {
            (i..t).any(|k| {
                let to = self.code.insns[k].target.map_or(0, |u| self.idx(u));
                // (the other arm follows the `goto` that ends the first one)
                let first = k + 1 + usize::from(self.code.insns[k].op == Op::Goto);
                let own = |q: usize| self.jump_srcs[q].iter().all(|&s| s > k && s < to);
                let jumps = matches!(self.code.insns[k].op, Op::Goto | Op::IfTrue | Op::IfFalse);
                jumps && to > t && to <= end && (first..to).all(own)
            })
        };
        let uses_below = |k: usize| {
            let depth = self.depth[k];
            depth >= 0 && depth - stack_effect(&self.code.insns[k]).0 < height as i32
        };
        let targets = self.blocks.iter().filter(|&&pc| {
            let open = |c: &Brk| c.block && c.break_pc == Some(pc);
            !self.ctxs.iter().any(open)
        });
        targets
            // (where the region goes on, wherever that is)
            .map(|&pc| (if self.exits.last() == Some(&(end, pc)) { end } else { self.idx(pc) }, pc))
            .filter(|&(t, pc)| {
                let to = self.idx(pc);
                t > i + 1
                    && t <= end
                    && back.map_or(true, |b| b < t)
                    && self.depth.get(to).copied() == Some(height as i32)
                    && self.jump_srcs.get(to).is_some_and(|s| s.iter().any(|&s| s >= i && s < t))
                    && closed(t)
                    && !in_arm(t)
                    && !(inside && (i..t).any(uses_below))
            })
            .max()
    }

    /// Does the store at `i` start `with (o) { ... }`?  The object is kept in
    /// a variable that each name of the body is first looked up in; the body
    /// goes on to the last of them, at least.
    fn with_end(&self, i: usize, end: usize) -> Option<usize> {
        let ins = &self.code.insns[i];
        if !matches!(ins.op, Op::SetLoc | Op::PutLoc) || i == 0 || self.op_at(i - 1) != Some(Op::ToObject) {
            return None;
        }
        let last = *self.with_uses.get(&ins.arg)?;
        let height = self.depth[i] - 1;
        // the first place after it that no jump into or out of the body crosses
        let (mut t, mut k) = (last + 1, i + 1);
        while t <= end {
            while k < t {
                for &s in &self.jump_srcs[k] {
                    if s <= i {
                        return None;
                    }
                    t = t.max(s + 1);
                }
                // (one that leaves the region is a `break`, `continue`, ...)
                if let Some(to) = self.code.insns.get(k)?.target.map(|to| self.idx(to)).filter(|&to| to < end) {
                    t = t.max(to);
                }
                k += 1;
            }
            if t <= end && (t == self.code.insns.len() || self.depth[t] == height || self.depth[t] < 0) {
                return Some(t);
            }
            t += 1;
        }
        None
    }

    /// `with (o) { ... }` for the code after the store at `i`, up to `t`: a
    /// block labeled `with` that starts with the object (as `...o`, which is
    /// no statement otherwise).
    fn with_block(&mut self, i: usize, t: usize, st: &mut Stack, out: &mut Vec<Stmt>) {
        let ins = self.code.insns[i].clone();
        let o = self.popx(st);
        let name = self.read_var(&Var::Local(self.arg_count() + ins.arg as usize));
        self.in_with.push(name.clone());
        let mut inner = st.clone();
        if ins.op == Op::SetLoc {
            self.push(&mut inner, name);
        }
        let mut body = vec![Stmt::Expr(Expr::Spread(Box::new(o)))];
        if let Some(s) = self.region(i + 1, t, inner, &mut body) {
            *st = s;
        }
        out.push(Stmt::Labeled("with".into(), Box::new(Stmt::Block(body))));
    }

    /// `L1: { ... break L1; ... }` for the code from `i` to `t`.  What follows
    /// it is at `pc`.
    fn labeled_block(
        &mut self,
        (i, t): (usize, usize),
        pc: u32,
        st: &Stack,
        out: &mut Vec<Stmt>,
        opened: &mut Vec<usize>,
    ) {
        self.ctxs.push(Brk {
            block: true,
            break_pc: Some(pc),
            cont_pc: None,
            label: None,
            used_label: false,
            is_loop: false,
            head_pc: None,
            round_pc: None,
        });
        let mut body = Vec::new();
        self.region_exit(i, t, st.clone(), pc, &mut body);
        let Some(ctx) = self.ctxs.pop() else { return };
        let label = ctx.label.filter(|_| ctx.used_label);
        // what comes before the first jump need not be in the block
        let mut first = label.as_ref().and_then(|l| body.iter().position(|s| breaks_to(s, l))).unwrap_or(body.len());
        // (but the variables of a `for (let ...)` that starts it)
        if matches!(body.get(first), Some(Stmt::While(..) | Stmt::For(..))) {
            let own = |s: &Stmt| {
                let names = super::passes::block_names(std::slice::from_ref(s));
                !names.is_empty() && names.iter().all(|n| self.is_renewed(n))
            };
            first = body[..first].iter().rposition(|s| !own(s)).map_or(0, |k| k + 1);
        }
        let rest = body.split_off(first);
        out.append(&mut body);
        if let (Some(l), false) = (label, rest.is_empty()) {
            opened.push(out.len());
            out.push(Stmt::Labeled(l, Box::new(Stmt::Block(rest))));
        }
    }

    /// `v.e.is_pure()`.  An array literal under construction is asked about
    /// after each element: only the new ones are looked at.
    fn is_pure(&self, v: &SVal) -> bool {
        let Expr::Array(items) = &v.e else { return v.e.is_pure() };
        let seen = match self.pure_array.get() {
            Some((id, n)) if id == v.id && n <= items.len() => n,
            _ => 0,
        };
        let pure = items[seen..].iter().flatten().all(|e| e.is_pure());
        if pure {
            self.pure_array.set(Some((v.id, items.len())));
        }
        pure
    }

    /// Values on the stack whose evaluation has side effects.
    fn impure_entries(&self, st: &Stack, inherited: &[u32]) -> Vec<u32> {
        if self.pure_depth > 0 || st.len() <= inherited.len() && st.iter().all(|v| inherited.contains(&v.id)) {
            self.pure_array.set(None);
            return Vec::new();
        }
        st.iter()
            .filter(|v| {
                !inherited.contains(&v.id)
                    && !matches!(v.e, Expr::Internal(_))
                    && !self.is_pure(v)
                    && !self.consumed.contains(&v.id)
            })
            .map(|v| v.id)
            .collect()
    }

    /// Keep evaluation order: statements were emitted (at `mark` and after)
    /// while values with side effects, evaluated before them, were still
    /// pending on the stack.  Evaluate those into temporaries first.
    ///
    /// `switch (x++) { default: if (c) break; ... }` leaves `x++` on the
    /// stack across the whole body.
    fn spill(&mut self, pending: &[u32], mark: usize, st: &mut Stack, out: &mut Vec<Stmt>) {
        if pending.is_empty() || out.len() <= mark {
            return;
        }
        if has_effects(&out[mark..]) {
            self.spill_at(pending, mark, st, out);
        }
    }

    /// Statements emitted (at `mark` and after) in the middle of an
    /// expression, `f(a(), (b(), c))`: hold their effects for a comma
    /// expression.  Returns false if they stay statements.
    fn hold(
        &mut self,
        pending: &[u32],
        mark: usize,
        held: &mut Vec<Held>,
        st: &mut Stack,
        out: &mut Vec<Stmt>,
    ) -> bool {
        if out.len() <= mark || !has_effects(&out[mark..]) {
            return true;
        }
        let pending: Vec<u32> = pending.iter().copied().filter(|id| st.iter().any(|v| v.id == *id)).collect();
        let last = held.last().map(|h| h.height);
        let plain = |s: &Stmt| match s {
            Stmt::Expr(_) => true,
            Stmt::Decl(_, ds) => ds.iter().all(|(_, init)| init.is_none()),
            _ => false,
        };
        if !(self.inside || !pending.is_empty() || !held.is_empty())
            || last.is_some_and(|h| st.len() < h)
            || !out[mark..].iter().all(plain)
        {
            return false;
        }
        let mut effects = Vec::new();
        for s in out.split_off(mark) {
            match s {
                Stmt::Expr(e) => effects.push(e),
                s => out.push(s),
            }
        }
        match held.last_mut() {
            Some(h) if h.height == st.len() => h.effects.extend(effects),
            _ => held.push(Held { height: st.len(), at: mark, effects, pending }),
        }
        true
    }

    /// Before instruction `i`: a held effect joins the value that follows it
    /// once that value is complete, when `i` also takes what lies below.
    fn settle_held(&mut self, i: usize, end: usize, held: &mut Vec<Held>, st: &mut Stack, out: &mut Vec<Stmt>) {
        if held.is_empty() {
            return;
        }
        let ins = &self.code.insns[i];
        // a folded condition leaves a jump to the next instruction
        let control = ins.target.is_some_and(|t| t != self.code.pc_of(i + 1)) && !ins.is_cond_jump();
        let leaves = ins.leaves();
        if control || (!self.active_loops.contains(&i) && self.find_backedge(i, end).is_some()) {
            return self.flush_held(held, st, out);
        }
        let rest = st.len().saturating_sub(stack_effect(ins).0 as usize);
        while held.last().is_some_and(|h| rest < h.height) {
            if !self.join_held(held, st) {
                return self.flush_held(held, st, out);
            }
        }
        if leaves {
            self.flush_held(held, st, out);
        }
    }

    /// `(effects, value)` for the last held effects, if there is a value.
    fn join_held(&mut self, held: &mut Vec<Held>, st: &mut Stack) -> bool {
        let Some(v) = held.last().and_then(|h| st.get(h.height)).cloned() else { return false };
        let e = self.materialize(v.e);
        if matches!(e, Expr::Internal(_)) {
            return false;
        }
        let Some(h) = held.pop() else { return false };
        let mut items = h.effects;
        match e {
            Expr::Seq(xs) => items.extend(xs),
            e => items.push(e),
        }
        st[h.height] = self.sv(Expr::Seq(items));
        true
    }

    /// Emit held effects as statements after all.
    fn flush_held(&mut self, held: &mut Vec<Held>, st: &mut Stack, out: &mut Vec<Stmt>) {
        let Some(at) = held.first().map(|h| h.at) else { return };
        let after = out.split_off(at.min(out.len()));
        for h in held.drain(..) {
            self.spill_all(&h.pending, st, out);
            let later = st.split_off(h.height.min(st.len()));
            for e in h.effects {
                self.spill_before(&e, st, out);
                out.push(Stmt::Expr(e));
            }
            st.extend(later);
        }
        out.extend(after);
    }

    fn spill_all(&mut self, pending: &[u32], st: &mut Stack, out: &mut Vec<Stmt>) {
        let at = out.len();
        self.spill_at(pending, at, st, out);
    }

    fn spill_at(&mut self, pending: &[u32], mark: usize, st: &mut Stack, out: &mut Vec<Stmt>) {
        let mut at = mark;
        for &id in pending {
            let Some(v) = st.iter().find(|v| v.id == id).cloned() else { continue };
            if v.e.is_pure() || matches!(v.e, Expr::Internal(_)) {
                continue;
            }
            let mut e = self.materialize(v.e);
            let whole = e.clone();
            // the object of `a().f`, still to be passed as `this`
            let below = st.iter().position(|x| x.id == id).and_then(|p| p.checked_sub(1)).map(|p| st[p].clone());
            if let (
                Expr::Member { obj, .. } | Expr::Index { obj, .. } | Expr::Private { obj, .. },
                Some(SVal { e: this, id: this_id }),
            ) = (&mut e, below)
            {
                if self.consumed.contains(&this_id) && !this.is_pure() && self.materialize(this) == **obj {
                    let tmp = self.new_tmp();
                    out.insert(at, assign_stmt(&tmp, std::mem::replace(&mut **obj, Expr::id(&tmp))));
                    at += 1;
                    for x in st.iter_mut().filter(|x| x.id == this_id) {
                        x.e = Expr::id(&tmp);
                    }
                }
            }
            let tmp = self.new_tmp();
            // `if (v) ...; use(v)`: test the temporary
            if self.tested == Some(id) {
                if let Some(Stmt::If(c, ..)) = out.get_mut(at) {
                    replace_tested(c, &whole, &tmp);
                }
            }
            out.insert(at, assign_stmt(&tmp, e));
            at += 1;
            for x in st.iter_mut().filter(|x| x.id == id) {
                x.e = Expr::id(&tmp);
            }
        }
    }

    // --------------------------------------------------------- control --

    pub fn control(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Flow {
        let ins = self.code.insns[i].clone();
        match ins.op {
            Op::IfFalse | Op::IfTrue => self.cond_jump(i, end, st, out),
            Op::Goto => self.goto_op(i, end, st, out),
            Op::Catch => self.try_op(i, end, st, out),
            Op::Gosub => Flow::Next,
            Op::Ret => Flow::Stop,
            Op::ForInStart => {
                let v = self.pop(st);
                let _ = v;
                let m = self.mk(Mk::ForInEnum);
                self.push(st, m);
                Flow::Next
            }
            // `with (o) f(x)` looks for `f` and `x` in `o` first: the code
            // after this names them (see `with_block`)
            Op::WithGetVar
            | Op::WithPutVar
            | Op::WithDeleteVar
            | Op::WithMakeRef
            | Op::WithGetRef
            | Op::WithGetRefUndef => {
                let o = self.pop(st);
                let outer = i > 0 && self.op_at(i - 1) == Some(Op::GetVarRef);
                if ins.arg2 == 1 && !outer && !self.in_with.contains(&o.e) {
                    self.warn("a name is looked up in an unknown `with` object");
                }
                Flow::Next
            }
            _ => {
                let (pop, push) = stack_effect(&ins);
                for _ in 0..pop {
                    let _ = self.pop(st);
                }
                for _ in 0..push {
                    self.push(st, Expr::Raw(format!("/* {} */ undefined", ins.op.info().name)));
                }
                self.warn(&format!("unsupported control opcode {}", ins.op.info().name));
                Flow::Next
            }
        }
    }

    /// break / continue statement for a jump to `target`, if any.
    fn jump_stmt(&mut self, target: u32) -> Option<Stmt> {
        let n = self.ctxs.len();
        for k in (0..n).rev() {
            let c = self.ctxs[k].clone();
            if c.break_pc.is_some_and(|b| self.same_target(b, target)) {
                let innermost = k == n - 1 && !c.block;
                let label = if innermost { None } else { Some(self.ctx_label(k)) };
                return Some(Stmt::Break(label));
            }
            let ends_round = c.round_pc.is_some_and(|b| self.same_target(b, target));
            if c.is_loop && (ends_round || c.cont_pc.is_some_and(|b| self.same_target(b, target))) {
                let innermost_loop = self.ctxs[k + 1..].iter().all(|x| !x.is_loop);
                let label = match innermost_loop {
                    true if ends_round || c.round_pc.is_none() => None,
                    true => Some(OWN_CONTINUE.to_string()),
                    false if ends_round => Some(format!("{ROUND_END}{}", self.ctx_label(k))),
                    false => Some(self.ctx_label(k)),
                };
                return Some(Stmt::Continue(label));
            }
            if c.is_loop && c.head_pc.is_some_and(|b| self.same_target(b, target)) {
                let innermost_loop = self.ctxs[k + 1..].iter().all(|x| !x.is_loop);
                let label = if innermost_loop { String::new() } else { self.ctx_label(k) };
                return Some(Stmt::Continue(Some(format!("{HEAD_CONTINUE}{label}"))));
            }
        }
        None
    }

    /// A jump with no structured meaning: `break`/`continue`, or `return;`
    /// when it lands on `return_undef` (jump threading leaves those).
    fn jump_or_return(&mut self, target: u32) -> Option<Stmt> {
        self.jump_stmt(target).or_else(|| self.lands_on_return(target).then_some(Stmt::Return(None)))
    }

    /// A jump to `t` with no structured form, kept as a comment.
    fn unstructured(&mut self, t: u32) -> Stmt {
        self.gotos.push(t);
        if !self.wanted.contains(&t) {
            self.wanted.push(t);
        }
        self.trouble += 1;
        Stmt::Comment(format!("goto 0x{t:04x} (unstructured)"))
    }

    fn lands_on_return(&self, target: u32) -> bool {
        let ti = self.idx(target);
        self.code.insns.get(ti).is_some_and(|x| x.pc == target && x.op == Op::ReturnUndef)
    }

    fn ctx_label(&mut self, k: usize) -> String {
        if self.ctxs[k].label.is_none() {
            let l = self.new_label();
            self.ctxs[k].label = Some(l);
        }
        self.ctxs[k].used_label = true;
        self.ctxs[k].label.clone().unwrap()
    }

    /// Is a jump to `target` the natural exit of the region ending at
    /// `end`?
    fn is_region_exit(&self, target: u32, end: usize) -> bool {
        let exit = self.exits.last().filter(|x| x.0 == end).map(|x| x.1);
        if self.same_target(self.pc(end), target) {
            // a loop body that ends in a nested loop: its end is where the
            // next round starts, the code there is where `break` leads
            let round = exit.filter(|&pc| !self.same_target(pc, target));
            let breaks = |c: &Brk| {
                c.is_loop
                    && c.round_pc.or(c.cont_pc) == round
                    && c.break_pc.is_some_and(|b| self.same_target(b, target))
            };
            return round.is_none() || !self.ctxs.last().is_some_and(breaks);
        }
        exit.is_some_and(|pc| self.same_target(pc, target))
    }

    // ------------------------------------------------------------ goto --

    fn goto_op(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Flow {
        let ins = self.code.insns[i].clone();
        let Some(t) = ins.target else { return Flow::Next };
        let ti = self.idx(t);
        if ti == i + 1 {
            return Flow::Next;
        }
        // An arm with a constant value (`x ?? (0 && y)`): the test of the
        // value is decided already, and the rest of the arm is dead.
        if let Some(truth) = self.constant_arm(i, end) {
            self.push(st, Expr::Bool(truth));
            return Flow::Goto(end);
        }
        // Out-of-line initialiser: goto A; ...; A: <init>; goto i+1
        if ti > i + 1 && ti < end {
            if let Some(f) = self.for_without_test(i, ti, end, st, out) {
                return f;
            }
            if let Some(f) = self.relocated_goto(i, ti, end, st, out) {
                return f;
            }
        }
        // switch with the default clause first
        if ti > i + 1 && ti < end {
            if let Some(f) = self.switch_op(i, end, st, out) {
                return f;
            }
        }
        if i + 1 == end && self.is_region_exit(t, end) {
            return Flow::Next;
        }
        // (after the end of a round, not the `continue` that skips it)
        let round = i.checked_sub(1).filter(|k| self.rounds.contains(k)).and_then(|_| {
            let to_next = |c: &&Brk| c.is_loop && c.cont_pc.is_some_and(|pc| self.same_target(pc, t));
            self.ctxs.iter().rev().find(to_next)?.round_pc
        });
        if let Some(s) = self.jump_stmt(round.unwrap_or(t)) {
            out.push(s);
            return Flow::Stop;
        }
        if self.is_region_exit(t, end) {
            // leaving the region: the code up to its end is either dead
            // (skip it) or reached by other jumps (continue there)
            let live = (i + 1..end).any(|k| !self.jump_srcs[k].is_empty());
            return if live { Flow::Stop } else { Flow::Goto(end) };
        }
        if ti > i && ti <= end {
            // skip over unreachable code
            self.warn("forward goto skips code");
            return Flow::Goto(ti);
        }
        if self.lands_on_return(t) {
            out.push(Stmt::Return(None));
            return Flow::Stop;
        }
        let g = self.unstructured(t);
        out.push(g);
        Flow::Stop
    }

    /// `goto A; X...; goto D; A: INIT...; goto X` -> evaluate INIT, then X.
    fn relocated_goto(&mut self, i: usize, ai: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        let back_pc = self.pc(i + 1);
        // find `goto back_pc` after A
        let k = (ai..end).find(|&k| {
            let x = &self.code.insns[k];
            x.op == Op::Goto && x.target == Some(back_pc)
        })?;
        let before = &self.code.insns[ai - 1];
        if before.leaves() {
            // X ends the function: `goto D` led to that instruction
            let s1 = self.region(ai, k, st.clone(), out)?;
            self.region(i + 1, ai, s1, out);
            return Some(Flow::Stop);
        }
        if before.op != Op::Goto {
            return None;
        }
        let d = before.target?;
        if d < self.pc(k + 1) && !self.jump_stmt_peek(d) {
            return None;
        }
        let s1 = self.region(ai, k, st.clone(), out)?;
        let s2 = self.region(i + 1, ai - 1, s1, out)?;
        *st = s2;
        Some(self.after_relocated(d, k + 1, end, out))
    }

    /// Continue after relocated code whose X left with `goto D`: the code at
    /// `next`, behind INIT, is not reached from it.
    fn after_relocated(&mut self, d: u32, next: usize, end: usize, out: &mut Vec<Stmt>) -> Flow {
        let di = self.idx(d);
        if di == next || (next >= end && self.is_region_exit(d, end)) {
            return Flow::Goto(next);
        }
        if let Some(s) = self.jump_stmt(d) {
            out.push(s);
            return Flow::Stop;
        }
        if self.is_region_exit(d, end) {
            let live = (next..end).any(|k| !self.jump_srcs[k].is_empty());
            return if live { Flow::Stop } else { Flow::Goto(end) };
        }
        if di > next && di <= end {
            return Flow::Goto(di);
        }
        if self.lands_on_return(d) {
            out.push(Stmt::Return(None));
        } else {
            let g = self.unstructured(d);
            out.push(g);
        }
        Flow::Stop
    }

    // ---------------------------------------------------- conditionals --

    /// Parse a chain of conditional jumps forming one `&&`/`||` condition.
    /// Returns (fallthrough condition, jump target, next index, raw).
    fn cond_chain(&mut self, i: usize, end: usize, c: SVal, st: &Stack) -> (Expr, u32, usize, Option<(SVal, bool)>) {
        let ins = self.code.insns[i].clone();
        let jt = ins.op == Op::IfTrue;
        let ce = self.materialize(c.e.clone());
        let mut ft = if jt { negate(ce.clone()) } else { ce };
        let mut target = ins.target.unwrap_or(0);
        let mut raw = Some((c, jt));
        let mut j = i + 1;
        loop {
            // next conditional jump with straight-line code before it
            let mut k = j;
            let mut ok = true;
            // forward jumps that stay inside the operand (`a && (b ? c : d)`)
            let mut inner_max = 0u32;
            let mut grouped = None;
            while k < end {
                let x = &self.code.insns[k];
                // A lexical scope starts here. Folding its first test into
                // the enclosing condition can move a TDZ read out of scope.
                if x.op == Op::SetLocUninitialized && self.tdz_reads.contains(&x.arg) {
                    ok = false;
                    break;
                }
                if k > j && self.jump_srcs[k].iter().any(|&s| s < j || s > k) {
                    ok = false;
                    break;
                }
                if x.leaves() {
                    break;
                }
                if let Some(t) = x.target {
                    // a short circuit inside a value (`x ?? (b && c)`) that
                    // skips the test of that value: see `threaded_operand`
                    if x.pc < inner_max && x.is_cond_jump() && self.skips_test(t, self.idx(inner_max)) {
                        k += 1;
                        continue;
                    }
                    let inner = matches!(x.op, Op::Goto | Op::IfTrue | Op::IfFalse)
                        && t > x.pc
                        && !self.same_target(t, target)
                        && self.idx(t) < end;
                    if !inner {
                        break;
                    }
                    // a conditional jump that ends the operand ...
                    if matches!(x.op, Op::IfTrue | Op::IfFalse) && x.pc >= inner_max {
                        let probe = self.same_target(t, target) || self.same_target(target, self.pc(k + 1));
                        if probe {
                            break;
                        }
                        // ... or starts a nested group (`a || (b && c)`)
                        if k > j {
                            if let Some(g) = self.cond_group(&ft, j, k, end, st, target) {
                                grouped = Some(g);
                                break;
                            }
                        }
                    }
                    // ... or one that stays inside it
                    inner_max = inner_max.max(t);
                }
                k += 1;
            }
            if let Some((f2, t3, j2)) = grouped {
                ft = f2;
                target = t3;
                raw = None;
                j = j2;
                continue;
            }
            if !ok || k >= end || k == j || self.pc(k) < inner_max {
                break;
            }
            let x = self.code.insns[k].clone();
            if !matches!(x.op, Op::IfTrue | Op::IfFalse) {
                break;
            }
            // the operand is entered only by falling through: a jump back to
            // it from its own test (`if (c) { while (--b) {} }`) makes it a
            // loop header, not part of the condition
            if self.jump_srcs[j].iter().any(|&s| (s < i && !self.threaded.contains(&s)) || s >= k) {
                break;
            }
            let t2 = x.target.unwrap_or(0);
            let next_pc = self.pc(k + 1);
            let same = self.same_target(t2, target);
            let skip = self.same_target(target, next_pc) && target == next_pc;
            if !same && !skip {
                // a nested group: `a || (b && c)` jumps over the whole group
                if let Some((f2, t3, j2)) = self.cond_group(&ft, j, k, end, st, target) {
                    ft = f2;
                    target = t3;
                    raw = None;
                    j = j2;
                    continue;
                }
                break;
            }
            let (mut s2, pre) = match self.try_pure(j, k, st) {
                Some(s2) => (s2, Vec::new()),
                // (an `||` operand, or an `&&` one whose false target starts
                // an else branch: no nested `if` can stand for it)
                None if !same || self.needs_seq(target) => match self.try_seq(j, k, st) {
                    Some(r) => r,
                    None => break,
                },
                None => break,
            };
            // the operand must leave the stack below it alone: a chain that
            // replaces the value it tests (`v && w` kept as a value) is a
            // logical value, not a condition
            if s2.len() != st.len() + 1 || !same_ids(&s2[..st.len()], st) {
                break;
            }
            let c2 = s2.pop().unwrap();
            self.consumed.insert(c2.id);
            let c2e = self.materialize(c2.e);
            // statements of the operand: `a && (x = f(), x > 1)`
            let c2e = if pre.is_empty() {
                c2e
            } else {
                let mut v = pre;
                v.push(c2e);
                Expr::Seq(v)
            };
            let ft2 = if x.op == Op::IfTrue { negate(c2e) } else { c2e };
            if same {
                ft = Expr::Logical(LogOp::And, Box::new(ft), Box::new(ft2));
            } else {
                ft = Expr::Logical(LogOp::Or, Box::new(negate(ft)), Box::new(ft2));
                target = t2;
            }
            raw = None;
            j = k + 1;
        }
        (ft, target, j, raw)
    }

    /// See `cond_chain`: [j, k) computes a condition tested by the jump at
    /// `k`, which starts a chain of its own.  The chain so far falls through
    /// (to `j`) when `ft` holds and otherwise jumps to `target`.  When the
    /// group falls through exactly at `target`, the whole is
    /// `ft' = !ft || group`; when the group jumps to `target` too, it is
    /// `ft && group`.  Returns (condition, jump target, next index).
    #[allow(clippy::too_many_arguments)]
    fn cond_group(
        &mut self,
        ft: &Expr,
        j: usize,
        k: usize,
        end: usize,
        st: &Stack,
        target: u32,
    ) -> Option<(Expr, u32, usize)> {
        if self.rdepth >= MAX_REGION_DEPTH {
            return None;
        }
        let snap = self.save();
        let (mut s2, pre) = match self.try_pure(j, k, st) {
            Some(s2) => (s2, Vec::new()),
            None => self.try_seq(j, k, st)?,
        };
        if s2.len() != st.len() + 1 || !same_ids(&s2[..st.len()], st) {
            self.restore(snap);
            return None;
        }
        let c2 = s2.pop()?;
        self.consumed.insert(c2.id);
        self.rdepth += 1;
        // no nested `if` can stand for a part of the group either
        let seq = self.seq_operands;
        self.seq_operands |= self.needs_seq(target);
        let (g, gt, gj, _) = self.cond_chain(k, end, c2, st);
        self.seq_operands = seq;
        self.rdepth -= 1;
        if gj <= k || gj > end {
            self.restore(snap);
            return None;
        }
        // `(x = f(), x) && c`: the statements come before the whole group
        let nested_if = !pre.is_empty();
        let g = if pre.is_empty() {
            g
        } else {
            let mut all = pre;
            all.push(g);
            Expr::Seq(all)
        };
        let gend = self.pc(gj);
        if target == gend {
            return Some((Expr::Logical(LogOp::Or, Box::new(negate_cond(ft.clone())), Box::new(g)), gt, gj));
        }
        // (without an else branch, a nested `if` reads better)
        if self.same_target(gt, target) && (!nested_if || self.needs_seq(target)) {
            return Some((Expr::Logical(LogOp::And, Box::new(ft.clone()), Box::new(g)), gt, gj));
        }
        self.restore(snap);
        None
    }

    fn cond_jump(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Flow {
        let ins = self.code.insns[i].clone();
        let c = self.pop(st);
        let tested = self.tested;
        // out-of-line default initialiser:
        //   x; dup; is_undefined; if_true A; X: ...; goto D; A: drop; INIT; goto X
        if ins.op == Op::IfTrue {
            if let Some(f) = self.relocated_default(i, end, &c, st, out) {
                return f;
            }
        }
        if let Some(v) = self.returned_logical(i, end, &c, st) {
            st.pop();
            self.push(st, v);
            return Flow::Goto(end);
        }
        self.consumed.insert(c.id);
        let (mut ft, t, j, raw) = self.cond_chain(i, end, c, st);
        if let Some(v) = self.threaded_operand(i, j, end, &ft, t, st) {
            self.push(st, v);
            return Flow::Goto(end);
        }
        let ti = self.idx(t);
        let end_pc = self.pc(end);
        // In the last switch clause, `if (test) break; let x = ...`
        // must not become `if (!test) { let x = ... }` when test reads x.
        if t == end_pc
            && self.ctxs.last().is_some_and(|ctx| !ctx.is_loop && !ctx.block && ctx.break_pc == Some(t))
            && self.code.insns[j..end].iter().any(|x| x.op == Op::PutLoc && self.tdz_reads.contains(&x.arg))
        {
            out.push(Stmt::If(negate(ft), vec![Stmt::Break(None)], None));
            return Flow::Goto(j);
        }
        let forward_inside = t > self.pc(i) && (t < end_pc || (t == end_pc && self.is_region_exit(t, end)));
        let tix = if forward_inside {
            ti
        } else if t > end_pc && self.is_region_exit(t, end) {
            end
        } else {
            // break / continue / unstructured
            match self.jump_or_return(t) {
                Some(s) => out.push(Stmt::If(negate(ft), vec![s], None)),
                None => {
                    let g = self.unstructured(t);
                    out.push(Stmt::If(negate(ft), vec![g], None))
                }
            }
            return Flow::Goto(j);
        };
        if tix < j {
            let s = match self.jump_or_return(t) {
                Some(s) => s,
                None => self.unstructured(t),
            };
            out.push(Stmt::If(negate(ft), vec![s], None));
            return Flow::Goto(j);
        }
        // else branch?
        let mut else_range = None;
        if tix > j {
            let last = &self.code.insns[tix - 1];
            if last.op == Op::Goto && self.constant_arm(tix - 1, tix).is_none() {
                if let Some(e) = last.target {
                    let ei = self.idx(e);
                    if e > self.pc(tix) && ei <= end && !(ei == end && !self.is_region_exit(e, end)) {
                        else_range = Some((tix, ei));
                    } else if e > end_pc && self.is_region_exit(e, end) && tix < end {
                        else_range = Some((tix, end));
                    }
                }
            }
            // an else branch is not entered from the then branch: the goto
            // is then a `continue`/`break` of that branch (`if (c) { if (d)
            // x(); else continue; } y();`)
            if let Some((a, b)) = else_range {
                // (a conditional jump there is an operand of the test)
                let gotos = |k: usize| {
                    self.jump_srcs[k].iter().any(|&s| s >= j && s + 1 < tix && self.code.insns[s].op == Op::Goto)
                };
                // `if (c) { ...; if (d) continue; } y();`: the inner test goes
                // on to `y`, past a jump that leaves the round
                let last = self.code.insns[tix - 1].target;
                let mut goes_on =
                    self.jump_srcs[a].iter().any(|&s| s >= j && s + 1 < tix && self.code.insns[s].is_cond_jump());
                if let Some(t) = last.filter(|t| goes_on && !self.jump_stmt_peek(*t)) {
                    // (a labeled block that ends there may show it)
                    if !self.wanted.contains(&t) {
                        self.wanted.push(t);
                    }
                    goes_on = false;
                }
                if goes_on || (a..b).any(gotos) {
                    else_range = None;
                }
            }
        }
        // a then branch that ends with throw/return (a try statement, whose
        // last instruction is the rethrow) and leaves through jumps to one
        // point past `tix`: the code in between is the else branch
        let mut then_exit = None;
        if tix > j && else_range.is_none() {
            if let Some((e, e_pc)) = self.then_join(i, j, tix, end) {
                then_exit = Some(e_pc);
                else_range = Some((tix, e));
            }
        }
        let (then_end, next) = match (else_range, then_exit) {
            (Some((_, b)), Some(_)) => (tix, b),
            (Some((_, b)), None) => (tix - 1, b),
            (None, _) => (tix, tix),
        };

        // `x == null ? y : x` with a `throw` for each: the branch that leaves
        // takes the value tested, which must not be evaluated again there
        if self.always_leaves(j, then_end) {
            let dropped = self.op_at(j) == Some(Op::Drop);
            let testable = |v: &&SVal| {
                Some(v.id) == tested
                    && !matches!(v.e, Expr::Internal(_))
                    && !v.e.is_literal()
                    && (!dropped || v.e.is_pure())
            };
            if let Some(v) = st.iter().find(testable).cloned() {
                let e = self.materialize(v.e.clone());
                if tests(&ft, &e) {
                    let tmp = self.new_tmp();
                    replace_tested(&mut ft, &e, &tmp);
                    for x in st.iter_mut().filter(|x| x.id == v.id) {
                        x.e = Expr::id(&tmp);
                    }
                    // (`x?.f()`, `x || y` are found in this form; the variable
                    // is not needed otherwise)
                    if v.e.is_pure() {
                        self.copies.push((tmp.clone(), e.clone()));
                    }
                    out.push(assign_stmt(&tmp, e));
                }
            }
        }

        let mut then_out = Vec::new();
        // the then branch of if/else leaves through its trailing goto
        let then_exit = then_exit.or_else(|| {
            else_range.and_then(|_| self.code.insns.get(tix - 1)).filter(|x| x.op == Op::Goto).and_then(|x| x.target)
        });
        let then_st = match then_exit {
            Some(x) => self.region_exit(j, then_end, st.clone(), x, &mut then_out),
            None => self.region(j, then_end, st.clone(), &mut then_out),
        };
        let mut else_out = Vec::new();
        let else_st = match else_range {
            Some((a, b)) => self.region(a, b, st.clone(), &mut else_out),
            None => Some(st.clone()),
        };
        let merged = self.merge(ft, raw, then_out, then_st, else_out, else_st, tested, out);
        match merged {
            Some(s) => {
                *st = s;
                Flow::Goto(next)
            }
            None => {
                if next < end {
                    // code after an if whose branches both terminate can
                    // only be reached by other jumps
                    if self.jump_srcs[next].is_empty() {
                        return Flow::Stop;
                    }
                    // keep going with a best-effort stack
                    return Flow::Goto(next);
                }
                Flow::Stop
            }
        }
    }

    /// In `(a ? (b && c) : d) ? x : y`, QuickJS threads the short circuit of
    /// an arm past the shared test, straight to y (or to x, for `b || c`).
    /// The same goes for `a ?? (b && c)`.  The condition `ft` (entered at
    /// `i`) falls through to `j` or jumps to `t`; if the arm ends at `end`
    /// with a value for such a test, returns the arm's value, `ft && value`
    /// or `!ft || value`.  Only its truth matters: the test consumes it.
    fn threaded_operand(&mut self, i: usize, j: usize, end: usize, ft: &Expr, t: u32, st: &Stack) -> Option<Expr> {
        if j >= end {
            return None;
        }
        let (test, truth) = self.skipped_test(end, t)?;
        let (jumps, falls) = (self.code.insns[test].target?, self.pc(test + 1));
        // both ends hold one value more than the arm started with
        let depth = self.depth[i];
        if self.depth[end] != depth || self.depth[test] != depth {
            return None;
        }
        // a join: another arm brings its value too
        if test == end && !self.jump_srcs[test].iter().any(|&s| s < i) {
            return None;
        }
        // the rest of the arm is entered at `j` only, and leaves at `end` or
        // through short circuits of the same kind
        let (start_pc, end_pc, test_pc) = (self.pc(j), self.pc(end), self.pc(test));
        let contained = (j..end).all(|k| {
            let x = &self.code.insns[k];
            let threaded = x.is_cond_jump() && x.target.is_some_and(|to| to == jumps || to == falls);
            (threaded || x.target.map_or(true, |to| to > x.pc && to > start_pc && (to <= end_pc || to == test_pc)))
                && !(x.leaves() || x.op == Op::Ret)
                && self.jump_srcs[k].iter().all(|&s| if k == j { s >= i && s < j } else { s >= j && s < k })
        });
        if !contained {
            return None;
        }
        let snap = self.save();
        let (mut rest, pre) = match self.try_pure(j, end, st) {
            Some(s) => (s, Vec::new()),
            None => self.try_seq(j, end, st)?,
        };
        if rest.len() != st.len() + 1 || !same_ids(&rest[..st.len()], st) {
            self.restore(snap);
            return None;
        }
        let v = rest.pop()?;
        self.consumed.insert(v.id);
        let mut value = self.materialize(v.e);
        if !pre.is_empty() {
            let mut all = pre;
            all.push(value);
            value = Expr::Seq(all);
        }
        let (op, ft) = if truth { (LogOp::Or, negate_cond(ft.clone())) } else { (LogOp::And, ft.clone()) };
        self.threaded
            .extend((i..end).filter(|&k| self.code.insns[k].target.is_some_and(|to| to == jumps || to == falls)));
        Some(Expr::Logical(op, Box::new(ft), Box::new(value)))
    }

    /// `return t ? (a && b) : c`: the short circuit goes to the shared
    /// `return`, the right-hand side has one of its own:
    ///   a; dup; if_false R; drop; b; return; (c) R: return
    fn returned_logical(&mut self, i: usize, end: usize, c: &SVal, st: &Stack) -> Option<Expr> {
        let ins = self.code.insns[i].clone();
        let t = ins.target?;
        let nullish = i > 1 && self.op_at(i - 1) == Some(Op::IsUndefinedOrNull);
        if i == 0
            || end < i + 4
            || self.op_at(if nullish { i - 2 } else { i - 1 }) != Some(Op::Dup)
            || self.op_at(i + 1) != Some(Op::Drop)
            || self.op_at(end - 1) != Some(Op::Return)
            || t < self.pc(end)
            || !self.is_region_exit(t, end)
            || self.op_at(self.idx(t)) != Some(Op::Return)
        {
            return None;
        }
        let v = st.last()?.clone();
        let op = match (&c.e, ins.op) {
            (Expr::Bin(BinOp::Eq, x, n), Op::IfFalse) if nullish && **n == Expr::Null && **x == v.e => LogOp::Nullish,
            _ if nullish || v.id != c.id => return None,
            (_, Op::IfFalse) => LogOp::And,
            _ => LogOp::Or,
        };
        let base = st[..st.len() - 1].to_vec();
        let snap = self.save();
        self.exits.push((end - 1, t));
        let rhs = self.try_pure(i + 2, end - 1, &base);
        self.exits.pop();
        match rhs {
            Some(mut s) if s.len() == base.len() + 1 && same_ids(&s[..base.len()], &base) => {
                let rhs = self.materialize(s.pop()?.e);
                let lhs = self.materialize(v.e);
                Some(self.logical_or_assign(op, lhs, rhs))
            }
            _ => {
                self.restore(snap);
                None
            }
        }
    }

    /// See `cond_jump`: the join point of a then branch [j, tix) that does
    /// not fall through, entered at `i`.
    fn then_join(&self, i: usize, j: usize, tix: usize, end: usize) -> Option<(usize, u32)> {
        let last = &self.code.insns[tix - 1];
        let jpc = self.pc(j);
        let tpc = self.pc(tix);
        // ends with throw/return, or with the back jump of a loop inside it
        let back = last.op == Op::Goto && last.target.is_some_and(|t| t >= jpc && t < tpc);
        // A break/continue through a finally block ends in a goto to
        // the enclosing loop. Other paths can still skip the else arm.
        let leaves_loop = last.op == Op::Goto && last.target.is_some_and(|t| self.jump_stmt_peek(t));
        // (or with a `finally` block, without the dead jump after it)
        if !back && !leaves_loop && !last.leaves() && last.op != Op::Ret {
            return None;
        }
        let mut join = None;
        for x in &self.code.insns[j..tix] {
            if !matches!(x.op, Op::Goto | Op::IfTrue | Op::IfFalse) {
                continue;
            }
            let Some(t) = x.target else { continue };
            if t <= tpc || self.jump_stmt_peek(t) {
                continue;
            }
            match join {
                None => join = Some(t),
                Some(p) if p == t => {}
                Some(_) => return None,
            }
        }
        let e_pc = join?;
        if self.jump_stmt_peek(e_pc) {
            return None;
        }
        // the join may be the exit of the enclosing region
        let e = if self.idx(e_pc) > end && self.is_region_exit(e_pc, end) { end } else { self.idx(e_pc) };
        if e > end || (e < end && self.code.insns.get(e).is_some_and(|x| x.pc != e_pc)) {
            return None;
        }
        // the else code is entered only from the test or from inside itself
        for srcs in &self.jump_srcs[tix..e] {
            if srcs.iter().any(|&s| !(i..j).contains(&s) && !(tix..e).contains(&s)) {
                return None;
            }
        }
        Some((e, e_pc))
    }

    /// Is [a, b) entered only at `a` and left only at `b` (forward jumps
    /// inside it allowed)?
    fn self_contained(&self, a: usize, b: usize) -> bool {
        let (apc, bpc) = (self.pc(a), self.pc(b));
        (a..b).all(|k| {
            let x = &self.code.insns[k];
            x.target.map_or(true, |t| t > x.pc && t > apc && t <= bpc)
                && !(x.leaves() || x.op == Op::Ret)
                && (k == a || self.jump_srcs[k].iter().all(|&s| s >= a && s < k))
        })
    }

    /// The test of the value of an arm that ends at `end` (it falls into the
    /// test or jumps to it), if a jump to `t` skips it, and the truth of the
    /// value for which the test would go to `t`.
    fn skipped_test(&self, end: usize, t: u32) -> Option<(usize, bool)> {
        let mut test = end;
        for _ in 0..8 {
            let x = self.code.insns.get(test)?;
            match x.target {
                Some(to) if x.op == Op::Goto && to > x.pc => test = self.idx(to),
                _ => break,
            }
        }
        if !self.skips_test(t, test) {
            return None;
        }
        let x = &self.code.insns[test];
        Some((test, (x.op == Op::IfTrue) == (x.target == Some(t))))
    }

    /// Does the `goto` at `i`, in an arm that ends at `end`, stand for a
    /// constant value of the arm?  Returns the value's truth.
    fn constant_arm(&self, i: usize, end: usize) -> Option<bool> {
        let (test, truth) = self.skipped_test(end, self.code.insns[i].target?)?;
        let dead = |k: usize| self.jump_srcs[k].iter().all(|&s| s > i && s < end);
        let arm = self.depth[i] >= 0 && self.depth[test] == self.depth[i] + 1 && (i + 1..end).all(dead);
        arm.then_some(truth)
    }

    /// Does a jump to `t` skip the conditional jump at `test`, knowing where
    /// it would go?
    fn skips_test(&self, t: u32, test: usize) -> bool {
        self.code
            .insns
            .get(test)
            .is_some_and(|x| x.is_cond_jump() && t > x.pc && (x.target == Some(t) || t == self.pc(test + 1)))
    }

    /// Must a condition operand with statements, whose test jumps to
    /// `target`, be written as a comma expression?  So it is where no nested
    /// `if` can stand for it: `target` is an else branch or value, or the
    /// code right after the last test (`a || (x = f(), x) || b`).
    fn needs_seq(&self, target: u32) -> bool {
        let after_test = || {
            let ti = self.idx(target);
            ti > 0 && self.pc(ti) == target && self.code.insns[ti - 1].is_cond_jump()
        };
        self.seq_operands || self.starts_else(target) || self.is_value_join(target) || after_test()
    }

    /// Is `t` the start of an else branch (`then...; goto E; t: else...`)?
    fn starts_else(&self, t: u32) -> bool {
        let ti = self.idx(t);
        ti > 0
            && self.code.insns.get(ti).is_some_and(|x| x.pc == t)
            && self.code.insns[ti - 1].op == Op::Goto
            && self.code.insns[ti - 1].target.is_some_and(|e| e > t)
    }

    /// Would a jump to `t` be a break/continue? (no side effects)
    fn jump_stmt_peek(&self, t: u32) -> bool {
        self.ctxs.iter().any(|c| {
            c.break_pc.is_some_and(|b| self.same_target(b, t))
                || (c.is_loop && c.cont_pc.is_some_and(|b| self.same_target(b, t)))
                || (c.is_loop && c.round_pc.is_some_and(|b| self.same_target(b, t)))
                || (c.is_loop && c.head_pc.is_some_and(|b| self.same_target(b, t)))
        })
    }

    /// Does instruction `i` take the catch offset from below the value of a
    /// `return`?  Before 2024 a `nip` does it.
    fn takes_catch(&self, i: usize) -> bool {
        if self.op_at(i) != Some(Op::Nip) {
            return matches!(self.op_at(i), Some(Op::NipCatch | Op::IteratorCloseReturn));
        }
        // the way out of the statements around, up to the call of `finally`,
        // the end of the iterator or the `return` itself
        let mut rest = self.code.insns[i..].iter().skip_while(|x| matches!(x.op, Op::Nip | Op::Await));
        let Some(x) = rest.next() else { return false };
        let closes = matches!(x.op, Op::Gosub | Op::IteratorCloseReturn | Op::Rot3r) || x.leaves();
        closes || x.op == Op::Swap && rest.next().is_some_and(|x| self.prog.atoms.text(x.atom) == "return")
    }

    /// Does [from, to) end with `return` or `throw`, with no jump past it?
    /// (`yield` has a `return` that is skipped)
    fn always_leaves(&self, from: usize, to: usize) -> bool {
        let end = self.pc(to);
        from < to
            && self.code.insns[to - 1].leaves()
            && self.code.insns[from..to].iter().all(|x| x.op == Op::Gosub || x.target.map_or(true, |t| t < end))
    }

    /// Does the branch after the conditional jump `i` leave the function with
    /// values from below the test?  The other branch needs them too.
    fn leaves_with_values(&self, i: usize, end: usize) -> bool {
        let ins = &self.code.insns[i];
        let Some(to) = ins.target.filter(|_| ins.is_cond_jump()).map(|t| self.idx(t)) else { return false };
        if to > end || !self.always_leaves(i + 1, to) {
            return false;
        }
        let mut height = self.depth[i] - 1;
        for k in (i + 1..to).filter(|&k| self.depth[k] >= 0) {
            let left = self.depth[k] - stack_effect(&self.code.insns[k]).0;
            if left < height && self.code.insns[k].op != Op::Drop {
                return true;
            }
            // (`a && b`: `a` is dropped, `b` takes its place)
            height = height.min(left);
        }
        false
    }

    /// Combine the two branches of a conditional.  `tested`: the value whose
    /// copy was tested.  Code that looks the same is not the same value:
    /// `f() == null ? x : f()` calls `f` twice, unlike `f() ?? x`.
    #[allow(clippy::too_many_arguments)]
    fn merge(
        &mut self,
        ft: Expr,
        raw: Option<(SVal, bool)>,
        mut then_out: Vec<Stmt>,
        then_st: Option<Stack>,
        mut else_out: Vec<Stmt>,
        else_st: Option<Stack>,
        tested: Option<u32>,
        out: &mut Vec<Stmt>,
    ) -> Option<Stack> {
        match (then_st, else_st) {
            (None, None) => {
                self.emit_if(ft, then_out, else_out, out);
                None
            }
            (Some(s), None) | (None, Some(s)) => {
                self.emit_if(ft, then_out, else_out, out);
                Some(s)
            }
            (Some(ts), Some(es)) => {
                if ts.len() != es.len() {
                    self.warn("stack mismatch at join");
                    self.emit_if(ft, then_out, else_out, out);
                    return Some(if ts.len() < es.len() { ts } else { es });
                }
                let diff: Vec<usize> = (0..ts.len()).filter(|&k| ts[k].id != es[k].id).collect();
                if diff.is_empty() {
                    self.emit_if(ft, then_out, else_out, out);
                    return Some(ts);
                }
                // value-producing conditional
                let mut res = ts.clone();
                if diff.len() == 1 {
                    self.hoist(&mut then_out);
                    self.hoist(&mut else_out);
                }
                let simple = then_out.is_empty() && else_out.is_empty();
                let foldable = then_out.iter().chain(else_out.iter()).all(|s| matches!(s, Stmt::Expr(_)));
                if simple || (foldable && diff.len() == 1) {
                    for &k in &diff {
                        let mut a = self.materialize(ts[k].e.clone());
                        let mut b = self.materialize(es[k].e.clone());
                        if !then_out.is_empty() {
                            a = seq_of(std::mem::take(&mut then_out), a);
                        }
                        if !else_out.is_empty() {
                            b = seq_of(std::mem::take(&mut else_out), b);
                        }
                        let e = self.cond_value(&ft, raw.as_ref(), (&ts[k], a), (&es[k], b), tested);
                        res[k] = self.sv(e);
                    }
                    return Some(res);
                }
                // general case: temporaries
                let mut ft = ft;
                for &k in &diff {
                    let tmp = self.new_tmp();
                    let mut a = self.materialize(ts[k].e.clone());
                    let mut b = self.materialize(es[k].e.clone());
                    // a branch value that the condition tested (`x ?? y`:
                    // `dup; is_undefined_or_null`) is evaluated once, ahead
                    for (v, id) in [(a.clone(), ts[k].id), (b.clone(), es[k].id)] {
                        if Some(id) == tested && !v.is_literal() && tests(&ft, &v) {
                            let t0 = self.new_tmp();
                            if v.is_pure() {
                                self.copies.push((t0.clone(), v.clone()));
                            }
                            out.push(assign_stmt(&t0, v.clone()));
                            let id0 = Expr::id(&t0);
                            replace_tested(&mut ft, &v, &t0);
                            if id == ts[k].id {
                                a = id0.clone();
                            }
                            if id == es[k].id {
                                b = id0;
                            }
                        }
                    }
                    then_out.push(assign_stmt(&tmp, a));
                    else_out.push(assign_stmt(&tmp, b));
                    res[k] = self.sv(Expr::Id(tmp));
                }
                self.emit_if(ft, then_out, else_out, out);
                Some(res)
            }
        }
    }

    /// `x || (x = y)` -> `x ||= y` etc.
    fn logical_or_assign(&self, op: LogOp, l: Expr, r: Expr) -> Expr {
        if let Expr::Assign("", t, v) = &r {
            if let Pattern::Target(te) = &**t {
                // (the first releases do not have these operators)
                if **te == l && self.f.dialect.era() >= Era::Q2020_09 && self.may_update(te) {
                    let s = match op {
                        LogOp::And => "&&",
                        LogOp::Or => "||",
                        LogOp::Nullish => "??",
                    };
                    return Expr::Assign(s, t.clone(), v.clone());
                }
            }
        }
        Expr::Logical(op, Box::new(l), Box::new(r))
    }

    /// `t && (t = v)` is `t &&= v` if nothing is called for `t`, or if the
    /// store that was just made goes to the place that was read.
    fn may_update(&self, t: &Expr) -> bool {
        // (2020-07-05 does not have them: nothing but `||=` itself reads and
        // stores a place it finds once)
        let early = self.prog.july_or_september || self.prog.atoms.flavor == Flavor::Vanilla2020_07;
        !early && super::exec::is_simple_place(t)
            || self.last_store.as_ref().is_some_and(|(x, updates)| *updates && x == t)
    }

    /// `cond ? a : b` with the usual short-circuit recognitions.
    fn cond_value(
        &mut self,
        ft: &Expr,
        raw: Option<&(SVal, bool)>,
        then: (&SVal, Expr),
        els: (&SVal, Expr),
        tested: Option<u32>,
    ) -> Expr {
        // Express as (condition, value-if-true, value-if-false).
        let (c, tv, fv, t_id, f_id) = match raw {
            Some((c, jump_if_true)) => {
                let ce = self.materialize(c.e.clone());
                if *jump_if_true {
                    (ce, els.1, then.1, els.0.id, then.0.id)
                } else {
                    (ce, then.1, els.1, then.0.id, els.0.id)
                }
            }
            None => (ft.clone(), then.1, els.1, then.0.id, els.0.id),
        };
        let cid = raw.map(|r| r.0.id);
        // a || b, a && b
        if cid == Some(t_id) {
            return self.logical_or_assign(LogOp::Or, c, fv);
        }
        if cid == Some(f_id) {
            return self.logical_or_assign(LogOp::And, c, tv);
        }
        // a ?? b and optional chains
        if let Expr::Bin(BinOp::Eq, x, n) = &c {
            if **n == Expr::Null {
                if fv == **x && (x.is_pure() || Some(f_id) == tested) {
                    return self.logical_or_assign(LogOp::Nullish, (**x).clone(), tv);
                }
                let copied = x.is_pure() || tested.is_some();
                if tv == Expr::Undefined && copied {
                    if let Some(chain) = make_optional(&fv, x) {
                        return Expr::OptChain(Box::new(chain));
                    }
                }
                // delete a?.b
                if tv == Expr::Bool(true) && copied {
                    if let Expr::Unary(UnOp::Delete, target) = &fv {
                        if let Some(chain) = make_optional(target, x) {
                            return Expr::Unary(UnOp::Delete, Box::new(Expr::OptChain(Box::new(chain))));
                        }
                    }
                }
            }
        }
        if let Expr::Unary(UnOp::Not, inner) = c {
            return Expr::Cond(inner, Box::new(fv), Box::new(tv));
        }
        if tv == fv && c.is_pure() && !self.may_be_missing(&c) {
            return tv;
        }
        Expr::Cond(Box::new(c), Box::new(tv), Box::new(fv))
    }

    pub fn emit_if(&mut self, cond: Expr, then_out: Vec<Stmt>, else_out: Vec<Stmt>, out: &mut Vec<Stmt>) {
        match (then_out.is_empty(), else_out.is_empty()) {
            (true, true) => self.emit_effect(cond, out),
            (false, true) => out.push(Stmt::If(cond, then_out, None)),
            (true, false) => out.push(Stmt::If(negate(cond), else_out, None)),
            (false, false) => out.push(Stmt::If(cond, then_out, Some(else_out))),
        }
    }

    /// `x; dup; is_undefined; if_true A; X...; goto D; A: drop; INIT; goto X`
    fn relocated_default(
        &mut self,
        i: usize,
        end: usize,
        c: &SVal,
        st: &mut Stack,
        out: &mut Vec<Stmt>,
    ) -> Option<Flow> {
        let ins = &self.code.insns[i];
        let a = self.idx(ins.target?);
        if a <= i + 1 || a >= end {
            return None;
        }
        let Expr::Bin(BinOp::StrictEq, x, u) = &c.e else { return None };
        if **u != Expr::Undefined {
            return None;
        }
        let back = self.pc(i + 1);
        if self.op_at(a)? != Op::Drop {
            return None;
        }
        let k = (a + 1..end).find(|&k| {
            let y = &self.code.insns[k];
            y.op == Op::Goto && y.target == Some(back)
        })?;
        let before = &self.code.insns[a - 1];
        let ends = before.leaves();
        if before.op != Op::Goto && !ends {
            return None;
        }
        let d = before.target.unwrap_or(0);
        if !ends && d < self.pc(k + 1) && !self.jump_stmt_peek(d) {
            return None;
        }
        // the value tested is on top of the stack
        let v = st.pop()?;
        let mut s1 = st.clone();
        let s1r = self.region(a + 1, k, s1.clone(), out)?;
        s1 = s1r;
        let init = s1.pop()?;
        let init_e = self.materialize(init.e);
        let xe = self.materialize((**x).clone());
        let val = if matches!(xe, Expr::Undefined) {
            init_e
        } else {
            Expr::Cond(
                Box::new(Expr::Bin(BinOp::StrictEq, Box::new(xe.clone()), Box::new(Expr::Undefined))),
                Box::new(init_e),
                Box::new(xe),
            )
        };
        let _ = v;
        let mut s2 = st.clone();
        let nv = self.sv(val);
        s2.push(nv);
        if ends {
            // X ends the function: `goto D` led to that instruction
            self.region(i + 1, a, s2, out);
            return Some(Flow::Stop);
        }
        let s3 = self.region(i + 1, a - 1, s2, out)?;
        *st = s3;
        Some(self.after_relocated(d, k + 1, end, out))
    }

    // ----------------------------------------------------------- loops --

    fn find_backedge(&self, h: usize, end: usize) -> Option<usize> {
        let hpc = self.pc(h);
        let mut best = None;
        for &s in &self.jump_srcs[h] {
            if s >= h && s < end {
                let x = &self.code.insns[s];
                if matches!(x.op, Op::Goto | Op::IfTrue | Op::IfFalse) && x.target == Some(hpc) {
                    // a back jump that is part of an out-of-line
                    // initialiser is not a loop
                    if h > 0 && self.is_relocation_back(h - 1, s) {
                        continue;
                    }
                    best = Some(best.map_or(s, |b: usize| b.max(s)));
                }
            }
        }
        // A loop that ends with a nested loop has no back jump of its own
        // when the nested loop's exits are threaded to the header:
        //   H: if_false X; ...; I: ...; if_false H; ...; goto I; X:
        // The loop then ends with the nested loop's back jump.
        let mut b = best?;
        loop {
            let ext = (b + 1..end).rev().find(|&s| {
                let x = &self.code.insns[s];
                x.op == Op::Goto && x.target.is_some_and(|t| t < x.pc && self.idx(t) > h && self.idx(t) <= b)
            });
            match ext {
                Some(e) if self.open_loop_end(h, b, e) => b = e,
                _ => break,
            }
        }
        // QuickJS can fold `while (false)` to an unconditional exit
        // but keep a dead jump back to that exit. Emit the exit directly,
        // including when it is a continue of the enclosing loop.
        let header = &self.code.insns[h];
        if self.depth[b] < 0 && header.op == Op::Goto && header.target.is_some_and(|t| t < hpc || t > self.pc(b)) {
            return None;
        }
        Some(b)
    }

    /// See `find_backedge`: may the loop at `h`, so far ending at `b`, run
    /// on to the nested loop's back jump `e`?  Only if nothing in between
    /// leaves the loop elsewhere than to its header or exit.
    fn open_loop_end(&self, h: usize, b: usize, e: usize) -> bool {
        let hpc = self.pc(h);
        (b + 1..=e).all(|k| self.jump_srcs[k].iter().all(|&s| s >= h && s <= e))
            && (b + 1..=e).all(|k| match self.code.insns[k].target {
                Some(t) => {
                    let ti = self.idx(t);
                    t == hpc || (ti > h && ti <= e + 1)
                }
                None => true,
            })
    }

    /// Does the loop with header `h` end at `b` with a nested loop's back
    /// jump instead of its own (see `find_backedge`)?
    fn open_loop(&self, h: usize, b: usize) -> bool {
        self.code.insns[b].op == Op::Goto && self.code.insns[b].target != Some(self.pc(h))
    }

    fn is_relocation_back(&self, g: usize, s: usize) -> bool {
        let x = &self.code.insns[g];
        match x.op {
            Op::Goto | Op::IfTrue => x.target.is_some_and(|t| t > self.pc(g + 1) && self.idx(t) <= s),
            _ => false,
        }
    }

    fn do_loop(&mut self, h: usize, b: usize, end: usize, st: Stack, out: &mut Vec<Stmt>) -> Option<(usize, Stack)> {
        let back = self.code.insns[b].clone();
        let open = self.open_loop(h, b);
        // catch handlers of a `try` in the body may be placed after the
        // back jump: they belong to the loop, which then exits after them
        let mut after = if back.op == Op::Goto { self.loop_handlers_end(h, b) } else { b + 1 };
        // code after the back jump that only the loop reaches, followed by
        // the loop exit (`switch (...) {...} break;` of flattened code)
        let tail = if after != b + 1 {
            // (the last `continue` stands in that `try`)
            self.loop_tail(h, b).filter(|&e| back.op == Op::Goto && !open && e > after)
        } else if let Some(e) = self.switch_past_backedge(h, b, end) {
            Some(self.body_past_backedge(h, h, b, e, end).unwrap_or(e))
        } else {
            let own_exit = if back.op == Op::Goto && !open { self.loop_tail(h, b) } else { None };
            own_exit.or_else(|| self.body_past_backedge(h, h, b, after, end))
        };
        if let Some(t) = tail {
            after = t;
        }
        // a loop that ends its region leaves it through the region's exit
        // (jump threading sends the loop exit straight there)
        let exit_pc = if after == end {
            self.exits.iter().rev().find(|x| x.0 == end).map_or_else(|| self.pc(after), |x| x.1)
        } else {
            self.pc(after)
        };
        self.active_loops.push(h);
        let r = if back.op == Op::Goto || tail.is_some() {
            self.while_loop(h, b, exit_pc, tail, st, out)
        } else {
            self.do_while_loop(h, b, exit_pc, back.op == Op::IfTrue, st, out)
        };
        self.active_loops.pop();
        r.map(|s| (after, s))
    }

    /// The last back jump `b` continues the loop out of a `switch`: its other
    /// clauses, or just the `drop` of its value, follow.  Returns the end of
    /// that switch.
    fn switch_past_backedge(&self, h: usize, b: usize, end: usize) -> Option<usize> {
        let d = self.depth[h];
        let e = (b + 1..=end).find(|&k| k == end || self.depth[k] <= d)?;
        let own = |k: usize| self.jump_srcs[k].iter().all(|&s| s >= h && s < e);
        let entered = e > b + 1 && !self.jump_srcs[b + 1].is_empty();
        (entered && self.code.insns[b].op == Op::Goto && (b + 1..e).all(own)).then_some(e)
    }

    /// The loop with header `h` and back jump `b` exits (header condition)
    /// past code that follows `b` and is entered only from inside the
    /// loop: returns the index of that exit.
    fn loop_tail(&self, h: usize, b: usize) -> Option<usize> {
        let mut k = h;
        while k < b {
            let x = &self.code.insns[k];
            if x.target.is_some() || x.leaves() {
                break;
            }
            k += 1;
        }
        if k >= b || !matches!(self.code.insns[k].op, Op::IfFalse | Op::IfTrue) {
            return None;
        }
        let t = self.code.insns[k].target?;
        let ti = self.idx(t);
        if ti <= b + 1 || ti >= self.code.insns.len() || self.code.insns[ti].pc != t {
            return None;
        }
        // just a `goto` to the exit
        if self.same_target(self.pc(b + 1), t) {
            return None;
        }
        // the end of a round of the loop around is not in this one: the jump
        // over it is a `continue` of that loop
        if (b + 1..ti).any(|k| self.rounds.contains(&k)) {
            return None;
        }
        let mut entered = false;
        for e in b + 1..ti {
            for &s in &self.jump_srcs[e] {
                if s < h || s >= ti {
                    return None;
                }
                entered = true;
            }
            if let Some(x) = self.code.insns[e].target {
                let xi = self.idx(x);
                if xi < h || xi > ti {
                    return None;
                }
            }
        }
        entered.then_some(ti)
    }

    /// The last statements of a loop body that ends in `break` or `return`
    /// follow the last back jump `b`:
    ///   H: ...; if (done) goto E; ...; if (!found) goto H; X; E:
    /// Returns E, where the loop with the instructions from `h` on and the
    /// body from `body` on ends, if that is later than `from`.
    fn body_past_backedge(&self, h: usize, body: usize, b: usize, from: usize, end: usize) -> Option<usize> {
        // (in `for (let ...; TEST; UPDATE)` the update is last)
        if body == h && self.round_end(h, b).is_some() {
            return None;
        }
        let insns = &self.code.insns;
        // The last instruction of the statement that goes on at `k`.  A
        // `return` out of a `try` or `for of` takes the catch offset from
        // below its value: the depth is that of the loop again, but the value
        // is still there.
        let statement_end = |k: usize| {
            let mut returns = false;
            (k..end).find(|&q| {
                returns |= self.takes_catch(q);
                insns[q].leaves() || (!returns && self.depth.get(q + 1) == self.depth.get(h))
            })
        };
        let mut e = from;
        let mut handlers = 0;
        loop {
            let mut next = e;
            // jumps over the code after the back jump
            for (k, x) in insns.iter().enumerate().take(e).skip(h) {
                let Some(t) = x.target.filter(|&t| t > x.pc) else { continue };
                // (one that leaves the statement around the loop, a `try` or
                // `for of`, says nothing about the end of the loop)
                if x.op == Op::Gosub || (0..self.depth[h]).contains(&self.depth[k]) {
                    continue;
                }
                if x.op == Op::Catch {
                    let handler = self.idx(t);
                    handlers = handlers.max(handler);
                    // (the whole `try` is in the body)
                    if e > from && handler >= e {
                        next = next.max(statement_end(handler).map_or(end, |q| q + 1));
                    }
                    continue;
                }
                if self.idx(t) <= e || (e < insns.len() && self.same_target(self.pc(e), t)) || self.lands_on_return(t) {
                    continue;
                }
                // the exit of a loop that ends the body of another one leads
                // to the next round of that one (unless another `break`
                // shows where this one ends)
                let breaks = e < insns.len() && self.jump_srcs[e].iter().any(|&s| s >= h && s < e);
                if self.jump_stmt_peek(t) && (breaks || !self.is_region_exit(t, end) || end - e > 64) {
                    continue;
                }
                let ti = if self.is_region_exit(t, end) { end } else { self.idx(t) };
                next = next.max(ti);
            }
            // a nested loop that ends there
            for (s, x) in insns.iter().enumerate().take(end).skip(e) {
                if x.target.is_some_and(|t| t < x.pc && self.idx(t) > h && self.idx(t) < e) {
                    next = next.max(s + 1);
                }
            }
            // uses of the variables the body declares
            let own: std::collections::HashSet<i64> = insns[body..e.max(b + 1)]
                .iter()
                .filter(|x| x.op == Op::SetLocUninitialized)
                .map(|x| i64::from(x.arg))
                .collect();
            // #[expect(clippy::needless_range_loop, reason = "k indexes jump_srcs and statement_end too")]
            for (k, x) in insns.iter().enumerate().take(end).skip(e) {
                if self.jump_srcs[k].iter().any(|&s| s < h || s >= end) {
                    break;
                }
                let uses = matches!(
                    x.op,
                    Op::GetLoc | Op::GetLocCheck | Op::PutLoc | Op::PutLocCheck | Op::SetLoc | Op::SetLocCheck
                );
                let var = match x.op {
                    Op::MakeLocRef => Some(i64::from(x.arg2)),
                    _ => uses.then_some(i64::from(x.arg)),
                };
                if var.is_some_and(|v| own.contains(&v)) {
                    next = next.max(statement_end(k).map_or(end, |q| q + 1));
                }
            }
            // `return a ??= v`: still in the middle of an expression
            if next == e && e > from && e < end && self.depth[e] > self.depth[h] {
                next = statement_end(e).map_or(e, |q| q + 1);
            }
            if next == e {
                break;
            }
            e = next;
        }
        let closed = (b + 1..e).all(|k| self.jump_srcs[k].iter().all(|&s| s >= h && s < e));
        (e > from && e <= end && e > handlers && closed).then_some(e)
    }

    /// `for (...; ; UPDATE) BODY`: without a test, the update stays before
    /// the body, and a jump over it enters the loop:
    ///   goto B; U: UPDATE; B: BODY; goto U
    fn for_without_test(
        &mut self,
        i: usize,
        body_start: usize,
        end: usize,
        st: &mut Stack,
        out: &mut Vec<Stmt>,
    ) -> Option<Flow> {
        let u = i + 1;
        let plain = (u..body_start).all(|k| {
            let x = &self.code.insns[k];
            x.target.is_none() && !(x.leaves() || x.op == Op::Ret) && (k == u || self.jump_srcs[k].is_empty())
        });
        let level = self.depth[u] == self.depth[body_start] && self.depth[u] == self.depth[i];
        if !plain || !level || self.jump_srcs[u].iter().any(|&s| s < body_start) {
            return None;
        }
        let b = *self.jump_srcs[u].iter().max()?;
        if b >= end {
            return None;
        }
        let snap = self.save();
        let mut update = Vec::new();
        let level = self.region(u, body_start, st.clone(), &mut update).is_some_and(|s| s.len() == st.len());
        if !level || update.is_empty() || update.iter().any(|s| !matches!(s, Stmt::Expr(_))) {
            self.restore(snap);
            return None;
        }
        let from = self.loop_handlers_end(u, b);
        let body_end = self.body_past_backedge(u, body_start, b, from, end).unwrap_or(from);
        let exit_pc = if body_end == end {
            self.exits.iter().rev().find(|x| x.0 == end).map_or_else(|| self.pc(body_end), |x| x.1)
        } else {
            self.pc(body_end)
        };
        // the body ends in a back jump: of this loop, or of a nested one
        // whose exit is the update
        let last = &self.code.insns[body_end - 1];
        // (not the one that ends an out-of-line initialiser)
        let looped = last.op == Op::Goto
            && last.target.is_some_and(|t| {
                let relocated = |g: usize| {
                    let init = self.code.insns[g].target.map_or(0, |a| self.idx(a));
                    self.is_relocation_back(g, body_end - 1)
                        && self.insn(init - 1).is_some_and(|x| x.op == Op::Goto || x.leaves())
                };
                t < last.pc && !relocated(self.idx(t) - 1)
            });
        let cont_pc = self.pc(u);
        self.ctxs.push(Brk {
            block: false,
            break_pc: Some(exit_pc),
            cont_pc: Some(cont_pc),
            label: None,
            used_label: false,
            is_loop: true,
            head_pc: None,
            round_pc: self.round_end(u, b).map(|k| self.pc(k)),
        });
        let mut body = Vec::new();
        let falls = if looped {
            let own = last.target == Some(cont_pc);
            let stop = if own { body_end - 1 } else { body_end };
            self.region_exit(body_start, stop, st.clone(), cont_pc, &mut body);
            false
        } else {
            self.region_exit(body_start, body_end, st.clone(), exit_pc, &mut body).is_some()
        };
        if falls {
            body.push(Stmt::Break(None));
        }
        let ctx = self.ctxs.pop().unwrap();
        let mut update: Vec<Expr> = update
            .into_iter()
            .filter_map(|s| match s {
                Stmt::Expr(e) => Some(e),
                _ => None,
            })
            .collect();
        let update = if update.len() == 1 { update.remove(0) } else { Expr::Seq(update) };
        out.push(self.wrap_label(ctx, Stmt::For(None, None, Some(update), body)));
        Some(if body_end >= end { Flow::Goto(end) } else { Flow::Goto(body_end) })
    }

    /// End of the catch handlers that directly follow the back jump `b` of
    /// the loop with header `h` and are entered only from inside the loop.
    fn loop_handlers_end(&self, h: usize, b: usize) -> usize {
        let n = self.code.insns.len();
        let mut e = b + 1;
        while e < n {
            let epc = self.pc(e);
            let handler = (h..b).any(|k| self.code.insns[k].op == Op::Catch && self.code.insns[k].target == Some(epc));
            // a finally block, called from the loop and its handlers
            let fin = (h..e).any(|k| self.code.insns[k].op == Op::Gosub && self.code.insns[k].target == Some(epc));
            if fin && self.jump_srcs[e].iter().all(|&s| s >= h && s < e) {
                let d = self.depth[e];
                e = match (e..n)
                    .take_while(|&k| k == e || !self.jump_srcs[k].iter().any(|&s| s < e))
                    .find(|&k| self.code.insns[k].op == Op::Ret && self.depth[k] == d)
                {
                    Some(r) => r + 1,
                    // it never completes normally: up to the first point
                    // reached from outside it
                    None => (e + 1..n).find(|&k| self.jump_srcs[k].iter().any(|&s| s < e)).unwrap_or(n),
                };
                continue;
            }
            if !handler || self.jump_srcs[e].iter().any(|&s| s < h || s > b) {
                break;
            }
            // the rethrow of a catch clause: `throw` / `gosub finally; throw`
            match self.op_at(e) {
                Some(Op::Throw) => {
                    e += 1;
                    continue;
                }
                Some(Op::Gosub) if self.op_at(e + 1) == Some(Op::Throw) => {
                    e += 2;
                    continue;
                }
                _ => {}
            }
            // binding code, `catch L2`, clause body, then L2: `throw` or
            // `gosub finally; throw`
            let Some(c2) = (e..n.min(e + 64)).find(|&k| self.code.insns[k].op == Op::Catch) else { break };
            let Some(t2) = self.code.insns[c2].target else { break };
            let h2 = self.idx(t2);
            let next = match self.op_at(h2) {
                Some(Op::Throw) => h2 + 1,
                Some(Op::Gosub) if self.op_at(h2 + 1) == Some(Op::Throw) => h2 + 2,
                _ => break,
            };
            if next <= e {
                break;
            }
            e = next;
        }
        e
    }

    /// Start of the straight-line code that runs from just after a link
    /// of a do-while condition chain (a conditional jump to the header or
    /// forward into the condition) to `s`.
    fn back_to_link(&self, s: usize, h: usize, b: usize, d: i32) -> Option<usize> {
        let hpc = self.pc(h);
        let mut q = s;
        while q > h + 1 {
            let y = &self.code.insns[q - 1];
            let next = self.pc(q);
            let plain = y.target.map_or(true, |t| y.op == Op::Goto && t == next)
                && !y.leaves()
                && !matches!(y.op, Op::Ret | Op::Gosub | Op::IfTrue | Op::IfFalse);
            if !plain || self.jump_srcs[q].iter().any(|&j| j != q - 1) {
                break;
            }
            q -= 1;
        }
        if q >= s || q <= h + 1 || self.depth[q] != d || !self.jump_srcs[q].is_empty() {
            return None;
        }
        let y = &self.code.insns[q - 1];
        let link = matches!(y.op, Op::IfTrue | Op::IfFalse)
            && y.target.is_some_and(|t| t == hpc || (t > self.pc(q) && t <= self.code.insns[b].pc));
        link.then_some(q)
    }

    /// Does code in [from, s) jump into (s, b]?  By the raw targets and the
    /// threaded ones (`jump_srcs`).
    fn enters_from_before(&self, from: usize, s: usize, b: usize) -> bool {
        self.enters_from_before_but(from, s, b, None)
    }

    fn enters_from_before_but(&self, from: usize, s: usize, b: usize, except: Option<usize>) -> bool {
        let (spc, bpc) = (self.pc(s), self.code.insns[b].pc);
        let other = |j: usize| j >= from && j < s && Some(j) != except;
        (from..s).any(|j| other(j) && self.code.insns[j].target.is_some_and(|t| t > spc && t <= bpc))
            || (s + 1..=b).any(|k| self.jump_srcs[k].iter().any(|&j| other(j)))
    }

    /// The value of a condition operand [start, end): straight-line code or
    /// a value join (`b && c`) without statements.
    fn cond_operand(&mut self, start: usize, end: usize, st: &Stack) -> Option<Stack> {
        if let Some(s) = self.try_pure(start, end, st) {
            return Some(s);
        }
        let snap = self.save();
        let mut stmts = Vec::new();
        match self.region(start, end, st.clone(), &mut stmts) {
            Some(s) if stmts.is_empty() => Some(s),
            _ => {
                self.restore(snap);
                None
            }
        }
    }

    /// Is `u` just the exit of a nested loop that ends right before it
    /// (`for (...) { for (...) {} X; }`)?  Every jump to it comes from
    /// inside that loop: it is no `continue` target.
    fn nested_loop_exit(&self, h: usize, u: usize) -> bool {
        let Some(prev) = u.checked_sub(1).map(|p| &self.code.insns[p]) else { return false };
        let Some(t) = prev.target.filter(|&t| prev.op == Op::Goto && t < prev.pc) else { return false };
        let h2 = self.idx(t);
        h2 >= h && !self.jump_srcs[u].is_empty() && self.jump_srcs[u].iter().all(|&s| s >= h2 && s < u)
    }

    /// Find a for-loop update region [u, b).
    fn find_update(&self, h: usize, body_start: usize, b: usize) -> Option<usize> {
        // a jump from inside the body to the header is a `continue`: with an
        // update region it would target the update instead
        if self.jump_srcs.get(h).is_some_and(|v| v.iter().any(|&s| s > h && s < b)) {
            return None;
        }
        let mut cands: Vec<usize> = Vec::new();
        for k in body_start..b {
            if let Some(t) = self.code.insns[k].target {
                let ti = self.idx(t);
                if ti > body_start && ti < b && t > self.code.insns[k].pc && !self.nested_loop_exit(h, ti) {
                    cands.push(ti);
                }
            }
        }
        // `body; close_loc x; update; goto test` (for-let loops)
        if cands.is_empty() {
            let only_backedge = self.jump_srcs.get(h).is_some_and(|v| v.iter().all(|&s| s == b || s < h));
            if !only_backedge {
                // a `continue` jumps to the header: keep a while loop
            } else if let Some(c) =
                (body_start..b).rev().find(|&k| self.code.insns[k].op == Op::CloseLoc && self.depth[k] >= 0)
            {
                if c + 1 < b {
                    cands.push(c);
                }
            }
        }
        cands.sort_unstable();
        cands.dedup();
        for u in cands {
            // the variables of the iteration end right before the update
            let close = (u..b).rev().find(|&k| self.code.insns[k].op == Op::CloseLoc && self.depth[k] >= 0);
            // (a `continue` goes past the end of the round)
            let after_round = |k: usize| k > 0 && self.rounds.contains(&(k - 1));
            let u = close.unwrap_or(if after_round(u) { u - 1 } else { u });
            // straight-line code with no other entry
            let ok = (u..b).all(|k| {
                let x = &self.code.insns[k];
                x.target.is_none()
                    && !(x.leaves() || x.op == Op::Ret)
                    && (k == u || self.jump_srcs[k].is_empty() || (k == u + 1 && after_round(k)))
            });
            // a jump to the back jump itself skips the update: a `continue`
            let skips = self.jump_srcs[b].iter().any(|&s| s >= h && s < u);
            if ok && !skips && self.depth.get(u) == self.depth.get(b) {
                return Some(u);
            }
        }
        None
    }

    fn while_loop(
        &mut self,
        h: usize,
        b: usize,
        exit_pc: u32,
        tail: Option<usize>,
        st: Stack,
        out: &mut Vec<Stmt>,
    ) -> Option<Stack> {
        // condition at the top?
        let mut cond: Option<Expr> = None;
        let mut body_start = h;
        let mut k = h;
        while k < b {
            let x = &self.code.insns[k];
            if x.target.is_some() || x.leaves() {
                break;
            }
            k += 1;
        }
        if k < b && matches!(self.code.insns[k].op, Op::IfFalse | Op::IfTrue) {
            let x = self.code.insns[k].clone();
            let t = x.target.unwrap_or(0);
            // `while (a && !b)` leaves with `lnot; if_false`: an `if_true` to
            // the exit is an `if (b) break;` that starts the body
            let breaks = |x: &Insn| x.op == Op::IfTrue && x.target.is_some_and(|t| self.same_target(t, exit_pc));
            let limit = (k..b).find(|&m| breaks(&self.code.insns[m])).unwrap_or(b);
            if limit > k && (self.same_target(t, exit_pc) || t == exit_pc) {
                if let Some(mut s) = self.try_pure(h, k, &st) {
                    if s.len() == st.len() + 1 {
                        let c = s.pop().unwrap();
                        self.consumed.insert(c.id);
                        // condition chain (&&, ||)
                        let (ft, t2, next, _) = self.cond_chain(k, limit, c, &s);
                        if self.same_target(t2, exit_pc) {
                            cond = Some(ft);
                            body_start = next;
                        }
                    }
                }
            }
        }
        let open = self.open_loop(h, b);
        let mut update = if tail.is_some() || open { None } else { self.find_update(h, body_start, b) };
        // the update must be expressions only: a jump to the code after a
        // nested statement (`for (...) { try {} catch {} let t = x; }`) can
        // pass for a `continue` target
        if let Some(u) = update {
            let snap = self.save();
            let tmps = (self.uses_tmp.len(), self.tmp_count);
            let mut us = Vec::new();
            let _ = self.region(u, b, st.clone(), &mut us);
            self.restore(snap);
            self.uses_tmp.truncate(tmps.0);
            self.tmp_count = tmps.1;
            if us.iter().any(|s| !matches!(s, Stmt::Expr(_))) {
                update = None;
            }
        }
        let (mut body, us, ctx) = loop {
            let snap = self.save();
            let tmps = (self.uses_tmp.len(), self.tmp_count);
            let cont_pc = self.pc(update.unwrap_or(h));
            let round = self.round_end(h, b);
            self.ctxs.push(Brk {
                block: false,
                break_pc: Some(exit_pc),
                cont_pc: Some(round.map_or(cont_pc, |k| self.pc(k + 1))),
                label: None,
                used_label: false,
                is_loop: true,
                head_pc: None,
                round_pc: round.map(|k| self.pc(k)),
            });
            let mut body = Vec::new();
            if let Some(body_end) = tail {
                // the body runs on past the back jump; falling off its end
                // leaves the loop
                if self.region_exit(body_start, body_end, st.clone(), exit_pc, &mut body).is_some() {
                    body.push(Stmt::Break(None));
                }
            } else {
                // an open loop's last instruction belongs to the nested loop
                let body_end = update.unwrap_or(if open { b + 1 } else { b });
                let _ = self.region_exit(body_start, body_end, st.clone(), cont_pc, &mut body);
            }
            let mut us = Vec::new();
            if let Some(u) = update {
                let _ = self.region(u, b, st.clone(), &mut us);
            }
            let ctx = self.ctxs.pop().unwrap();
            // what uses the body's own variables is no update but the end of
            // the body, so nothing `continue`s there
            let own = super::passes::bound_to_block(&body, &us);
            if own > 0 && continues_loop(&body, &ctx) {
                self.restore(snap);
                self.uses_tmp.truncate(tmps.0);
                self.tmp_count = tmps.1;
                update = None;
                continue;
            }
            body.extend(us.drain(..own));
            break (body, us, ctx);
        };
        let mut upd = None;
        if update.is_some() {
            if us.iter().any(|s| !matches!(s, Stmt::Expr(_))) {
                self.warn("statements dropped from a for-loop update");
            }
            let mut exprs: Vec<Expr> = us
                .into_iter()
                .filter_map(|s| match s {
                    Stmt::Expr(e) => Some(e),
                    _ => None,
                })
                .collect();
            // without a `continue`, only an update of what the condition
            // tests tells a `for` from the end of a `while` body
            let tested = cond.as_ref().map(|c| super::passes::used_ids(&[Stmt::Expr(c.clone())])).unwrap_or_default();
            // (what follows a new binding belongs to the next round)
            let next_round = update.is_some_and(|u| self.renewed(u).is_some());
            if !next_round && !ctx.used_label && !super::passes::has_own_continue(&body) {
                let steps = |e: &Expr| super::passes::stepped_var(e).is_some_and(|n| tested.contains(n));
                let ends = |e: &Expr| super::passes::stepped_var(e).is_none();
                let tail = exprs.iter().rposition(ends).map_or(0, |k| k + 1);
                let first = exprs[tail..].iter().position(steps).map_or(exprs.len(), |k| tail + k);
                body.extend(exprs.drain(..first).map(Stmt::Expr));
            }
            if !exprs.is_empty() {
                upd = Some(if exprs.len() == 1 { exprs.into_iter().next().unwrap() } else { Expr::Seq(exprs) });
            }
        }
        let stmt = match upd {
            Some(u) => Stmt::For(None, cond, Some(u), body),
            None => Stmt::While(cond.unwrap_or(Expr::Bool(true)), body),
        };
        out.push(self.wrap_label(ctx, stmt));
        Some(st)
    }

    /// The body of a do-while turned into `while (true) { body; cond }`:
    /// its own `continue`s must still run the condition's statements, so
    /// they become a `break` out of a labeled block around the body.
    ///
    /// QuickJS (2024-01-13) hangs on a `break label` out of a `finally`
    /// block there: then the `continue`s repeat the condition instead.  The
    /// condition is at `start`.
    fn continue_to_cond(
        &mut self,
        body: Vec<Stmt>,
        cond_stmts: &[Stmt],
        cond: Option<&Expr>,
        start: u32,
        ctx: &mut Brk,
    ) -> Vec<Stmt> {
        if cond_stmts.is_empty() || !continues_loop(&body, ctx) {
            return body;
        }
        let own = ctx.label.clone();
        let mut probe = body.clone();
        let l = format!("L{}", self.label_count + 1);
        if !super::passes::own_continue_replace(&mut probe, &Stmt::Break(Some(l)), own.as_deref()) {
            let l = self.new_label();
            // QuickJS 2024 treats an unqualified break in this labeled
            // block as an exit from the block. Name the loop explicitly.
            let outer = ctx.label.clone().unwrap_or_else(|| format!("L{}", self.label_count + 1));
            if label_breaks(&mut probe, &outer) {
                ctx.label.get_or_insert_with(|| self.new_label());
                ctx.used_label = true;
            }
            if let Some(own) = &own {
                ctx.used_label = names_label(&probe, own) || names_label(cond_stmts, own);
            }
            return vec![Stmt::Labeled(l, Box::new(Stmt::Block(probe)))];
        }
        // (in a nested loop or `switch`, only the label leads to this one)
        let mut nested = own.as_ref().is_some_and(|l| super::passes::continues_to(&body, l));
        super::passes::visit_nested(&body, &mut |s| nested |= matches!(s, Stmt::Switch(..)));
        let own = nested.then(|| {
            ctx.used_label = true;
            ctx.label.get_or_insert_with(|| self.new_label()).clone()
        });
        // (before the `finally` of a statement around the `continue`, or in
        // reach of its `catch`)
        let ctx = &*ctx;
        let mut early = false;
        super::passes::visit_nested(&body, &mut |s| {
            early |= match s {
                Stmt::Try(b, c, f) => {
                    let c = c.as_ref().filter(|_| f.is_some());
                    continues_loop(b, ctx) || c.is_some_and(|c| continues_loop(&c.1, ctx))
                }
                Stmt::ForOf(_, _, b, _) => own.as_ref().is_some_and(|l| super::passes::continues_to(b, l)),
                _ => false,
            }
        });
        if early {
            self.trouble += 1;
            // (a labeled block may show it)
            self.wanted.push(start);
        }
        let mut again = cond_stmts.to_vec();
        if let Some(l) = &own {
            label_breaks(&mut again, l);
        }
        if let Some(c) = cond {
            again.push(Stmt::If(negate(c.clone()), vec![Stmt::Break(own.clone())], None));
        }
        again.push(Stmt::Continue(own.clone()));
        let mut body = body;
        super::passes::own_continue_replace(&mut body, &Stmt::Block(again), own.as_deref());
        body
    }

    pub fn wrap_label(&self, ctx: Brk, s: Stmt) -> Stmt {
        if ctx.used_label {
            Stmt::Labeled(ctx.label.unwrap_or_default(), Box::new(s))
        } else {
            s
        }
    }

    fn do_while_loop(
        &mut self,
        h: usize,
        b: usize,
        exit_pc: u32,
        jump_if_true: bool,
        st: Stack,
        out: &mut Vec<Stmt>,
    ) -> Option<Stack> {
        let d = self.depth.get(h).copied().unwrap_or(-1);
        // condition start: last statement boundary before b
        let mut c = b;
        for k in (h..b).rev() {
            if self.depth[k] == d {
                c = k;
                break;
            }
        }
        // include whole jump structures (fixed point: each pass rescans
        // from the new start)
        #[allow(clippy::mut_range_bound)]
        loop {
            let mut moved = false;
            // `..=b`: a jump to the back jump itself from before the
            // condition joins a value (`while (a ? b : c)`)
            for k in c..=b {
                for &s in &self.jump_srcs[k] {
                    if s < c && s >= h && k > c {
                        let mut nc = s;
                        while nc > h && self.depth[nc] != d {
                            nc -= 1;
                        }
                        if nc < c {
                            c = nc;
                            moved = true;
                        }
                    }
                }
                if let Some(t) = self.code.insns[k].target {
                    let ti = self.idx(t);
                    // (a jump to the header is a back jump of the condition)
                    if ti < c && ti > h && k != b {
                        let mut nc = ti;
                        while nc > h && self.depth[nc] != d {
                            nc -= 1;
                        }
                        if nc < c {
                            c = nc;
                            moved = true;
                        }
                    }
                }
            }
            if !moved {
                break;
            }
        }
        // `while (a || b)`: jump threading sends the operands before the
        // last one straight to the header too
        //   h: body; a; if_true h; b; if_true h
        // a `continue` that lands on pure code right before the condition
        // (`while (((0, x), c))`): that code starts the condition
        while let Some(t) = (h + 1..c).rev().find(|&k| self.depth[k] == d) {
            let entered = self.jump_srcs[t].iter().any(|&j| j >= h && j < t);
            let straight =
                (t..c).all(|k| self.code.insns[k].target.is_none() && (k == t || self.jump_srcs[k].is_empty()));
            let continues = self.jump_srcs[c].iter().any(|&j| j >= h && j < t);
            if !entered || !straight || continues {
                break;
            }
            let snap = self.save();
            let pure = self.try_pure(t, c, &st).is_some_and(|s| s.len() == st.len());
            self.restore(snap);
            if !pure {
                break;
            }
            c = t;
        }
        let hpc = self.pc(h);
        let mut chain = None;
        let plain_c = c;
        while c > h + 1 {
            if let Some(q) = self.back_to_link(c, h, b, d) {
                c = q;
            }
            // (value tests rewritten into plain jumps leave `nop`s)
            let mut k0 = c - 1;
            while k0 > h && self.code.insns[k0].op == Op::Nop {
                k0 -= 1;
            }
            let x = &self.code.insns[k0];
            // to the header, or forward to a later operand (`b && c || d`);
            // a jump to the condition's start is a `continue`
            let cpc = self.pc(c);
            let into_cond = |t: u32| t > cpc && t <= self.code.insns[b].pc;
            if !(matches!(x.op, Op::IfTrue | Op::IfFalse) && x.target.is_some_and(|t| t == hpc || into_cond(t))) {
                break;
            }
            // operand start: a point at the loop's depth that no jump from
            // before it skips (`b && c` drops at that depth inside)
            let mut s0 = k0;
            loop {
                while s0 > h && self.depth[s0] != d {
                    s0 -= 1;
                }
                // the previous link of the chain may jump past this operand
                let mut p = s0;
                while p > h && self.code.insns[p - 1].op == Op::Nop {
                    p -= 1;
                }
                let k0pc = self.pc(k0);
                let link = p.checked_sub(1).filter(|&q| {
                    let y = &self.code.insns[q];
                    matches!(y.op, Op::IfTrue | Op::IfFalse) && y.target.is_some_and(|t| t == hpc || t > k0pc)
                });
                if s0 > h && self.enters_from_before_but(h, s0, b, link) {
                    s0 -= 1;
                    continue;
                }
                break;
            }
            // straight-line code back to the previous link belongs to this
            // operand too (`a || (x, b)`)
            if let Some(q) = self.back_to_link(s0, h, b, d) {
                s0 = q;
            }
            // an operand may join values inside itself (`(b && c) || d`),
            // threading may send such a jump on to the next operand
            let k0pc = self.pc(k0 + 1);
            if s0 >= k0
                || self.depth[s0] != d
                || (s0..k0).any(|k| {
                    let x = &self.code.insns[k];
                    x.target.is_some_and(|t| t <= x.pc || t > k0pc)
                        || x.leaves()
                        || (k > s0 && self.jump_srcs[k].iter().any(|&j| j < s0 || j >= k0))
                })
            {
                break;
            }
            chain = Some(k0);
            c = s0;
        }
        // only the chain enters the condition
        if chain.is_some() && self.enters_from_before(0, c, b) {
            chain = None;
        }
        // a chain whose condition is not recovered: the plain form
        let snap = self.save();
        let mut retries = 0;
        let (mut body, cond_stmts, cond, mut declared_before, mut ctx);
        loop {
            let cont_pc = self.pc(c);
            self.ctxs.push(Brk {
                block: false,
                break_pc: Some(exit_pc),
                cont_pc: Some(cont_pc),
                label: None,
                used_label: false,
                is_loop: true,
                head_pc: (hpc != cont_pc).then_some(hpc),
                round_pc: None,
            });
            body = Vec::new();
            declared_before = self.declared.clone();
            let body_st = self.region_exit(h, c, st.clone(), cont_pc, &mut body);
            // a body that ends in `continue` reaches the condition only by
            // jumps, with the loop's entry stack
            let body_st = body_st.or_else(|| (!self.jump_srcs[c].is_empty()).then(|| st.clone()));
            let mut cstmts = Vec::new();
            // the condition's own jumps to the header loop again: in the
            // `while (true)` form it ends the body, so they are `continue`s
            if let Some(cx) = self.ctxs.last_mut() {
                cx.cont_pc = Some(hpc);
            }
            let cnd = match (body_st, chain) {
                (Some(bs), Some(k0)) => match self.cond_operand(c, k0, &bs) {
                    Some(mut s) if s.len() == bs.len() + 1 => {
                        let cv = s.pop().unwrap();
                        self.consumed.insert(cv.id);
                        // the fallthrough condition is the loop exit
                        // a loop condition has no better form than `a || (x, b)`
                        let seq = std::mem::replace(&mut self.seq_operands, true);
                        let (ft, t, next, _) = self.cond_chain(k0, b + 1, cv, &s);
                        self.seq_operands = seq;
                        // truthiness only: `!!a` is `a`
                        (next == b + 1 && t == hpc).then(|| negate_cond(ft))
                    }
                    _ => None,
                },
                (Some(bs), None) => {
                    let r = self.region(c, b, bs.clone(), &mut cstmts);
                    match r {
                        Some(mut s) if s.len() == st.len() + 1 => {
                            let cv = s.pop().unwrap();
                            let e = self.materialize(cv.e);
                            Some(if jump_if_true { e } else { negate(e) })
                        }
                        _ => None,
                    }
                }
                (None, _) => None,
            };
            let cx = self.ctxs.pop().unwrap();
            if chain.is_some() && cnd.is_none() {
                self.restore(snap.clone());
                chain = None;
                c = plain_c;
                continue;
            }
            // a jump the body could not express that lands on straight-line
            // code right before the condition is a `continue`: the
            // condition starts there (`while ((x++, c))`)
            let lands = |g: u32| {
                let t = self.idx(g);
                (t > h
                    && t < c
                    && self.code.insns[t].pc == g
                    && self.depth[t] == d
                    && (self.self_contained(t, c)
                        || (t..c).any(|k| {
                            let x = &self.code.insns[k];
                            x.is_cond_jump()
                                && x.target.is_some_and(|t| self.same_target(t, exit_pc))
                                && self.self_contained(t, k)
                                && self.self_contained(k + 1, b)
                        })))
                .then_some(t)
            };
            let start = self.gotos[snap.gotos..].iter().filter_map(|&g| lands(g)).min();
            if let (Some(t), true) = (start, retries < 3) {
                retries += 1;
                self.restore(snap.clone());
                chain = None;
                c = t;
                continue;
            }
            (cond_stmts, cond, ctx) = (cstmts, cnd, cx);
            break;
        }
        let start = self.pc(c);
        if cond.is_none()
            && !cond_stmts.iter().any(|s| !matches!(s, Stmt::Comment(_)))
            && self.code.insns[b].op != Op::Goto
        {
            self.warn("loop condition not recovered");
        }
        // `if (!a) break; ... while (b)` in the condition itself: `a && b`
        let (mut cond, mut cond_stmts) = (cond, cond_stmts);
        while let (Some(_), Some(Stmt::If(_, then, None))) = (&cond, cond_stmts.last()) {
            if !matches!(then[..], [Stmt::Break(None)]) {
                break;
            }
            if let (Some(b), Some(Stmt::If(a, ..))) = (cond.take(), cond_stmts.pop()) {
                cond = Some(Expr::Logical(LogOp::And, Box::new(negate_cond(a)), Box::new(b)));
            }
        }
        // variables declared in the body cannot be used in the condition
        let body_decls: Vec<String> = (0..self.declared.len())
            .filter(|&k| self.declared[k] && !declared_before[k])
            // (a `var` is in scope in the condition too)
            .filter(|&k| self.f.vardefs.get(k).map_or(true, |vd| vd.is_lexical))
            .map(|k| self.env.vardef_names[k].clone())
            .collect();
        // `continue`s to the header leave only the `while (true)` form
        let own = ctx.label.clone();
        let head = super::passes::head_continues(&mut body, false, own.as_deref());
        let (cond, cond_stmts) = match cond {
            Some(cnd) if head => {
                let mut cs = cond_stmts;
                cs.push(Stmt::If(negate(cnd), vec![Stmt::Break(None)], None));
                (None, cs)
            }
            c => (c, cond_stmts),
        };
        let stmt = match cond {
            Some(cnd) if cond_stmts.is_empty() && !mentions_any(&cnd, &body_decls) => Stmt::DoWhile(body, cnd),
            // statements of the condition (temporaries that keep its
            // evaluation order) go into it as a sequence: in a `while
            // (true)` form a `continue` of the body would skip them
            Some(cnd)
                if cond_stmts.iter().all(|s| matches!(s, Stmt::Expr(_)))
                    && !mentions_any(&cnd, &body_decls)
                    && !cond_stmts.iter().any(|s| matches!(s, Stmt::Expr(e) if mentions_any(e, &body_decls))) =>
            {
                let mut v: Vec<Expr> = cond_stmts
                    .into_iter()
                    .filter_map(|s| match s {
                        Stmt::Expr(e) => Some(e),
                        _ => None,
                    })
                    .collect();
                v.push(cnd);
                Stmt::DoWhile(body, Expr::Seq(v))
            }
            Some(cnd) => {
                let mut body = self.continue_to_cond(body, &cond_stmts, Some(&cnd), start, &mut ctx);
                body.extend(cond_stmts);
                body.push(Stmt::If(negate(cnd), vec![Stmt::Break(None)], None));
                Stmt::While(Expr::Bool(true), body)
            }
            None => {
                let mut body = self.continue_to_cond(body, &cond_stmts, None, start, &mut ctx);
                super::passes::head_continues(&mut body, true, own.as_deref());
                body.extend(cond_stmts);
                Stmt::While(Expr::Bool(true), body)
            }
        };
        out.push(self.wrap_label(ctx, stmt));
        Some(st)
    }

    // ------------------------------------------------------- for in/of --

    /// for_in_start / for_of_start / for_await_of_start followed by `goto`.
    fn for_in_of(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        let ins = self.code.insns[i].clone();
        let g = self.insn(i + 1)?.clone();
        if g.op != Op::Goto {
            return None;
        }
        let next_pc = g.target?;
        let ni = self.idx(next_pc);
        if ni <= i + 1 || ni >= end {
            return None;
        }
        let body_pc = self.pc(i + 2);
        // back-edge: conditional jump to the body
        let b = (ni..end).find(|&k| {
            let x = &self.code.insns[k];
            matches!(x.op, Op::IfFalse | Op::IfTrue) && x.target == Some(body_pc)
        })?;
        let is_in = ins.op == Op::ForInStart;
        let is_await = ins.op == Op::ForAwaitOfStart;
        // after the loop: drop + iterator_close (for-of) / drop + drop
        let close = b + 2;
        if close >= self.code.insns.len().max(end) {
            return None;
        }
        // (before `return`, QuickJS leaves out the last `drop`)
        let returns = self.op_at(close) == Some(Op::ReturnUndef);
        let cleans = matches!(self.op_at(close), None | Some(Op::Drop | Op::IteratorClose));
        if self.op_at(b + 1) != Some(Op::Drop) || !(returns || cleans) {
            // code in another order: something else would be left out
            self.warn("the end of a loop is not after it");
            return None;
        }
        let obj = self.pop(st);
        let obj_e = self.materialize(obj.e);
        let mut body_st = st.clone();
        if is_in {
            let m = self.mk(Mk::ForInEnum);
            self.push(&mut body_st, m);
        } else {
            // iterator, next method, catch offset
            for m in [Mk::IterSlot, Mk::IterSlot, Mk::CatchOffset] {
                let m = self.mk(m);
                self.push(&mut body_st, m);
            }
        }
        self.loop_bind.push(None);
        let slot = self.loop_bind.len() - 1;
        let iv = self.mk(Mk::IterValue(slot));
        self.push(&mut body_st, iv);
        let break_pc = self.pc(b + 2);
        self.ctxs.push(Brk {
            block: false,
            break_pc: Some(break_pc),
            cont_pc: Some(next_pc),
            label: None,
            used_label: false,
            is_loop: true,
            head_pc: None,
            round_pc: None,
        });
        let mut body = Vec::new();
        self.active_loops.push(i + 2);
        let _ = self.region_in((i + 2, ni), body_st, 1, next_pc, &mut body);
        self.active_loops.pop();
        let ctx = self.ctxs.pop().unwrap();
        let binding = self.loop_bind[slot]
            .clone()
            .unwrap_or(ForBinding { decl: Some(DeclKind::Const), pat: Pattern::Target(Box::new(Expr::id("_unused"))) });
        let stmt = if is_in { Stmt::ForIn(binding, obj_e, body) } else { Stmt::ForOf(binding, obj_e, body, is_await) };
        out.push(self.wrap_label(ctx, stmt));
        Some(Flow::Goto(if returns { close } else { close + 1 }))
    }

    /// `return x` in a loop of an asynchronous generator, which waits for the
    /// iterator to close:
    ///   nip_catch; nip; swap; get_field2 return; dup; is_undefined_or_null;
    ///   if_true A; call_method 0; iterator_check_object; await; goto B;
    ///   A: drop; B: drop
    /// The value stays on the stack.  Early releases of 2020 have one
    /// instruction for it:
    ///   iterator_close_return; async_iterator_close; if_true A; await; A: drop
    fn return_from_loop(&mut self, i: usize, st: &mut Stack) -> Option<Flow> {
        let early = [Op::IteratorCloseReturn, Op::AsyncIteratorClose, Op::IfTrue, Op::Await, Op::Drop];
        let early = early.iter().enumerate().all(|(k, op)| self.op_at(i + k) == Some(*op)).then_some(early.len());
        let first: &[Op] = match self.op_at(i)? {
            Op::NipCatch => &[Op::NipCatch, Op::Nip, Op::Swap],
            // (up to 2023)
            _ => &[Op::IteratorCloseReturn, Op::Drop, Op::Drop],
        };
        let rest = [
            Op::GetField2,
            Op::Dup,
            Op::IsUndefinedOrNull,
            Op::IfTrue,
            Op::CallMethod,
            Op::IteratorCheckObject,
            Op::Await,
            Op::Goto,
            Op::Drop,
            Op::Drop,
        ];
        let same = first.iter().chain(&rest).enumerate().all(|(k, op)| self.op_at(i + k) == Some(*op));
        let named = |x: &Insn| self.prog.atoms.text(x.atom) == "return";
        let later = (same && self.insn(i + first.len()).is_some_and(named)).then_some(first.len() + rest.len());
        let len = early.or(later)?;
        let v = self.pop(st);
        while let Some(x) = st.pop() {
            if matches!(self.mk_of(&x.e), Some(Mk::CatchOffset)) {
                break;
            }
        }
        st.truncate(st.len().saturating_sub(2));
        st.push(v);
        Some(Flow::Goto(i + len))
    }

    // ---------------------------------------------------------- idioms --

    pub fn idiom(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        let ins = self.code.insns[i].clone();
        let whole = match ins.op {
            Op::ForInStart | Op::ForOfStart | Op::ForAwaitOfStart => self.yield_star(i, st),
            Op::ArrayFrom if ins.arg == 0 => self.array_rest(i, st),
            Op::GetVarRef | Op::GetVarRefCheck | Op::GetLoc | Op::GetLocCheck => self.fields_init_call(i),
            Op::NipCatch | Op::IteratorCloseReturn => self.return_from_loop(i, st),
            _ => None,
        };
        if let Some(flow) = whole {
            // (all of its instructions are known)
            if let Flow::Goto(to) = flow {
                let to = to.min(self.read.len());
                self.read[i.min(to)..to].fill(true);
            }
            return Some(flow);
        }
        match ins.op {
            Op::ForInStart | Op::ForOfStart | Op::ForAwaitOfStart => self.for_in_of(i, end, st, out),
            Op::Dup => self.switch_op(i, end, st, out),
            Op::PushThis if i == 0 && self.role == Role::Module => self.module_prologue(st, out),
            Op::CallMethod => {
                let flow = self.static_init_call(&ins, st)?;
                self.read[i] = true;
                Some(flow)
            }
            _ => None,
        }
    }

    /// `dup; fclosure; set_home_object; call_method 0` on a class: static
    /// field initialiser.
    fn static_init_call(&mut self, ins: &Insn, st: &mut Stack) -> Option<Flow> {
        if ins.arg != 0 || st.len() < 2 {
            return None;
        }
        let n = st.len();
        let c = match self.mk_of(&st[n - 2].e) {
            Some(Mk::ClassCtor(c)) => *c,
            _ => return None,
        };
        let Expr::Func(_) = &st[n - 1].e else { return None };
        let f = st.pop().unwrap();
        let _this = st.pop().unwrap();
        if let Expr::Func(fd) = f.e {
            let k = self.store_func(fd);
            Rc::make_mut(&mut self.classes[c]).static_init.push(k);
        }
        self.push(st, Expr::Undefined);
        Some(Flow::Next)
    }

    /// `push_this; if_false L; <hoisted definitions>; return_undef; L:`
    fn module_prologue(&mut self, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        let x = self.insn(1)?.clone();
        if x.op != Op::IfFalse {
            return None;
        }
        let l = self.idx(x.target?);
        let _ = self.region(2, l, st.clone(), out);
        Some(Flow::Goto(l))
    }

    /// The call to the instance field initialiser in a constructor:
    /// `<class_fields_init>; dup; if_false L; <this>; swap; call_method 0; L: drop`
    fn fields_init_call(&mut self, i: usize) -> Option<Flow> {
        let ins = self.code.insns[i].clone();
        let var = match ins.op {
            Op::GetVarRef | Op::GetVarRefCheck => Var::Closure(ins.arg as usize),
            _ => Var::Local(self.arg_count() + ins.arg as usize),
        };
        if self.var_name(&var) != "<class_fields_init>" {
            return None;
        }
        let ops: Vec<Op> = (i + 1..i + 7).filter_map(|k| self.op_at(k)).collect();
        if ops.len() >= 5
            && ops[0] == Op::Dup
            && ops[1] == Op::IfFalse
            && ops[3] == Op::Swap
            && ops[4] == Op::CallMethod
        {
            // the final `drop` is optimised away before a return
            return Some(Flow::Goto(if ops.get(5) == Some(&Op::Drop) { i + 7 } else { i + 6 }));
        }
        None
    }

    /// Rest element of an array pattern:
    /// `array_from 0; push_0; L: for_of_next k; if_true E; define_array_el; inc; goto L; E: drop; drop`
    fn array_rest(&mut self, i: usize, st: &mut Stack) -> Option<Flow> {
        let ops: Vec<&Insn> = (i + 1..i + 10).filter_map(|k| self.insn(k)).collect();
        if ops.len() < 9 {
            return None;
        }
        if !(ops[0].op == Op::PushI32
            && ops[0].arg == 0
            && ops[1].op == Op::ForOfNext
            && ops[2].op == Op::IfTrue
            && ops[3].op == Op::DefineArrayEl
            && ops[4].op == Op::Inc
            && ops[5].op == Op::Goto
            && ops[6].op == Op::Drop
            && ops[7].op == Op::Drop)
        {
            return None;
        }
        let off = ops[1].arg as usize;
        // iterator position relative to the stack before array_from
        let n = st.len();
        let pos = (n + 2).checked_sub(3 + off)?;
        let p = match self.mk_of(&st.get(pos)?.e) {
            Some(Mk::PatArr(p)) => *p,
            _ => return None,
        };
        let m = self.mk(Mk::PatRestArr(p));
        self.push(st, m);
        Some(Flow::Goto(i + 9))
    }

    /// `yield*`: for_of_start; drop; undefined; undefined; L: iterator_next ...
    fn yield_star(&mut self, i: usize, st: &mut Stack) -> Option<Flow> {
        // Early QuickJS performs delegation in one instruction. Its two
        // operands are the iterator and next method of the same iterable.
        if self.op_at(i + 1) == Some(Op::Drop) && self.op_at(i + 2) == Some(Op::YieldStarV2) {
            return Some(Flow::Goto(i + 2));
        }
        let ops: Vec<Op> = (i + 1..i + 5).filter_map(|k| self.op_at(k)).collect();
        if ops != [Op::Drop, Op::Undefined, Op::Undefined, Op::IteratorNext] {
            return None;
        }
        // first if_true after iterator_next leads to the end sequence
        let k = (i + 5..self.code.insns.len()).find(|&k| self.code.insns[k].op == Op::IfTrue)?;
        let ln = self.idx(self.code.insns[k].target?);
        let tail: Vec<Op> = (ln..ln + 4).filter_map(|k| self.op_at(k)).collect();
        // (early releases of 2020 have the value there already)
        let skip = usize::from(tail.first() == Some(&Op::GetField));
        if tail.get(skip..skip + 3) != Some(&[Op::Nip; 3]) {
            return None;
        }
        let v = self.popx(st);
        self.push(st, Expr::Yield(Some(Box::new(v)), true));
        Some(Flow::Goto(ln + skip + 3))
    }

    // ---------------------------------------------------------- switch --

    /// Parse one group of case tests at `k`: `dup; <expr>; strict_eq; if_*`.
    /// Returns (tests with their body target, index after the group,
    /// failure target).
    fn case_group(&mut self, k: usize, end: usize, st: &Stack) -> Option<CaseGroup> {
        let mut tests = Vec::new();
        let mut j = k;
        loop {
            if self.op_at(j)? != Op::Dup {
                // after `if_true`s only: the optimiser inverted the last
                // test, whose fallthrough is the no-match path (default)
                //   dup; push 2; strict_eq; if_true BRK; <default>
                if tests.is_empty() {
                    return None;
                }
                let next = self.pc(j);
                return Some((tests, j, next));
            }
            // find strict_eq followed by a conditional jump
            // (an empty last clause at the end of the switch: the optimiser
            // turns `strict_eq; if_false L; L: drop` into `strict_eq; drop`)
            let mut q = j + 1;
            while q < end && !self.tests_case(q) {
                if self.code.insns[q].target.is_some() {
                    return None;
                }
                q += 1;
            }
            if q >= end {
                return None;
            }
            let mut s = st.clone();
            let d = s.last()?.clone();
            s.push(d);
            let mut s2 = self.try_pure(j + 1, q, &s)?;
            if self.code.insns[q].op == Op::IsNull {
                self.push(&mut s2, Expr::Null);
            }
            // The test may only push its value: the discriminant and its
            // copy stay untouched.  (A `dup` that feeds an assignment, as
            // in `switch ((x += 1) | 0)`, can reach the same depth by
            // accident.)
            if s2.len() != st.len() + 2 || s2.iter().zip(&s).any(|(a, b)| a.id != b.id || a.e != b.e) {
                return None;
            }
            let v = s2.pop()?;
            let ve = self.materialize(v.e);
            let jmp = self.code.insns[q + 1].clone();
            // (or into a jump to the next instruction)
            if jmp.op == Op::Drop || jmp.target == Some(self.pc(q + 2)) && self.op_at(q + 2) != Some(Op::Dup) {
                let next = self.pc(q + 2);
                tests.push((ve, next));
                return Some((tests, q + 2, next));
            }
            let t = jmp.target?;
            if jmp.op == Op::IfTrue {
                tests.push((ve, t));
                j = q + 2;
                continue;
            }
            // if_false: the body follows
            let body_pc = self.pc(q + 2);
            tests.push((ve, body_pc));
            return Some((tests, q + 2, t));
        }
    }

    pub fn switch_op(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        if st.is_empty() {
            return None;
        }
        let ins = self.code.insns[i].clone();
        // the static depth: in a `finally` block it also counts the return
        // address pushed by `gosub`, which `st` does not hold
        let d_depth = match self.depth.get(i) {
            Some(&d) if d > 0 => d as usize,
            _ => st.len(),
        };
        let mut groups: Vec<(usize, Vec<CaseTest>, usize)> = Vec::new();
        let mut default_first: Option<usize> = None;
        let first_group = if ins.op == Op::Goto {
            let t = self.idx(ins.target?);
            default_first = Some(i + 1);
            t
        } else {
            i
        };
        // (every clause group starts with a copy of the discriminant)
        if self.op_at(first_group) != Some(Op::Dup) {
            return None;
        }
        let snap = self.save();
        let mut k = first_group;
        let fail_target;
        loop {
            match self.case_group(k, end, st) {
                Some((tests, after, fail)) => {
                    groups.push((k, tests, after));
                    let fi = self.idx(fail);
                    if fi <= k || fi > end {
                        fail_target = fail;
                        break;
                    }
                    // next group?
                    if self.op_at(fi) == Some(Op::Dup) && self.case_group_peek(fi, end) {
                        k = fi;
                        continue;
                    }
                    fail_target = fail;
                    break;
                }
                None => {
                    if groups.is_empty() {
                        self.restore(snap);
                        return None;
                    }
                    return None;
                }
            }
        }
        if ins.op == Op::Goto && groups.is_empty() {
            self.restore(snap);
            return None;
        }
        // end of the switch: first `drop` at the discriminant depth after
        // every forward jump target seen so far.
        let start_scan = default_first.unwrap_or(i);
        let mut max_t = 0u32;
        let mut max_all = 0u32;
        let mut brk = None;
        for q in start_scan..end {
            let x = &self.code.insns[q];
            if x.op == Op::Drop
                && self.depth[q] as usize == d_depth
                && x.pc >= max_t
                // `>=`: an empty last clause (`case 2: break;` at the end)
                // starts right at the drop
                && q >= groups.last().map(|g| g.2).unwrap_or(i + 1)
            {
                let in_group = groups.iter().any(|g| q >= g.0 && q < g.2);
                if !in_group {
                    brk = Some(q);
                    break;
                }
            }
            if let Some(t) = x.target {
                // break/continue of enclosing statements leave the switch
                // (so does `return`, by way of a `finally` block)
                if t > x.pc && x.op != Op::Gosub && !self.jump_stmt_peek(t) {
                    // (and so does a jump that dropped the discriminant)
                    if !self.depth.get(self.idx(t)).is_some_and(|&d| d >= 0 && (d as usize) < d_depth) {
                        max_t = max_t.max(t);
                    }
                    max_all = max_all.max(t);
                }
            }
        }
        // No `drop` of the discriminant: every clause leaves the switch by
        // return/throw (the optimiser removed the unreachable end).
        // Or the clauses jump straight to a `return_undef` with the
        // discriminant left on the stack (threaded jumps): that is the
        // `break` target.
        let ret_brk = if brk.is_none() && max_all > 0 && self.lands_on_return(max_all) {
            let r = self.idx(max_all);
            (r < end && r >= groups.last().map(|g| g.2).unwrap_or(i + 1)).then_some(r)
        } else {
            None
        };
        let (brk, has_brk) = match brk {
            Some(b) => (b, true),
            None if ret_brk.is_some() => (ret_brk.unwrap_or(end), false),
            None if !groups.is_empty() => (end, false),
            None => {
                self.restore(snap);
                return None;
            }
        };
        let brk_pc = self.pc(brk);
        // with the default clause first (`goto` form) the no-match path can
        // only reach it or the end (`default: case 0:` both empty)
        let has_default = default_first.is_none() && !self.same_target(fail_target, brk_pc) && fail_target != brk_pc;
        // body entry points
        let mut entries: Vec<u32> = Vec::new();
        for g in &groups {
            for (_, t) in &g.1 {
                entries.push(*t);
            }
        }
        if has_default {
            entries.push(fail_target);
        }
        if let Some(df) = default_first {
            entries.push(self.pc(df));
        }
        entries.sort_unstable();
        entries.dedup();
        // segment boundaries: group starts and the end
        let mut bounds: Vec<usize> = groups.iter().map(|g| g.0).collect();
        bounds.push(brk);
        if ins.op == Op::Goto {
            bounds.push(i);
        }
        let disc = st.last().unwrap().clone();
        self.consumed.insert(disc.id);
        let disc_e = self.materialize(disc.e.clone());
        self.ctxs.push(Brk {
            block: false,
            break_pc: Some(brk_pc),
            cont_pc: None,
            label: None,
            used_label: false,
            is_loop: false,
            head_pc: None,
            round_pc: None,
        });
        let mut cases: Vec<SwitchCase> = Vec::new();
        for (n, &e) in entries.iter().enumerate() {
            let ei = self.idx(e);
            // labels for this entry
            for g in &groups {
                for (v, t) in &g.1 {
                    if *t == e {
                        cases.push(SwitchCase { test: Some(v.clone()), body: Vec::new() });
                    }
                }
            }
            if (has_default && fail_target == e) || default_first.is_some_and(|df| self.pc(df) == e) {
                cases.push(SwitchCase { test: None, body: Vec::new() });
            }
            // body extent
            let next_entry = entries.get(n + 1).map(|&x| self.idx(x)).unwrap_or(brk);
            let mut body_end = bounds.iter().copied().filter(|&b| b > ei).min().unwrap_or(brk).min(next_entry.max(ei));
            if body_end < ei {
                body_end = ei;
            }
            // trailing goto skipping the tests = fallthrough
            let mut stop = body_end;
            if stop > ei {
                let last = &self.code.insns[stop - 1];
                if last.op == Op::Goto && entries.get(n + 1).is_some_and(|&nx| last.target == Some(nx)) {
                    stop -= 1;
                }
            }
            let mut body = Vec::new();
            match entries.get(n + 1) {
                // past the end: it drops the discriminant and jumps
                _ if ei > brk => {
                    let to = match (self.op_at(ei), self.code.insns.get(ei + 1)) {
                        (Some(Op::Drop), Some(x)) => x.target.filter(|_| x.op == Op::Goto).unwrap_or(x.pc),
                        _ => e,
                    };
                    let jump = self.jump_or_return(to);
                    body.push(jump.unwrap_or_else(|| self.unstructured(to)));
                }
                // (the next clause is one of those)
                Some(&nx) if self.idx(nx) > brk => {
                    if self.region(ei, stop, st.clone(), &mut body).is_some() {
                        body.push(Stmt::Break(None));
                    }
                }
                Some(&nx) => {
                    let _ = self.region_exit(ei, stop, st.clone(), nx, &mut body);
                }
                None => {
                    let _ = self.region(ei, stop, st.clone(), &mut body);
                }
            }
            if let Some(last) = cases.last_mut() {
                last.body = body;
            }
        }
        let ctx = self.ctxs.pop().unwrap();
        let stmt = Stmt::Switch(disc_e, cases);
        out.push(self.wrap_label(ctx, stmt));
        // the discriminant is dropped at `brk`
        st.pop();
        if let Some(r) = ret_brk {
            return Some(Flow::Goto(r));
        }
        if !has_brk {
            return Some(Flow::Stop);
        }
        Some(Flow::Goto(brk + 1))
    }

    /// Does instruction `q` compare the value of a `switch` with a case?
    /// (`is_undefined` is a default value: `case undefined` becomes an `if`)
    fn tests_case(&self, q: usize) -> bool {
        let next = self.op_at(q + 1);
        match self.code.insns[q].op {
            Op::StrictEq | Op::IsNull => matches!(next, Some(Op::IfTrue | Op::IfFalse | Op::Drop)),
            _ => false,
        }
    }

    fn case_group_peek(&mut self, k: usize, end: usize) -> bool {
        // dup ... strict_eq if_*
        let mut q = k + 1;
        while q < end && q < k + 64 {
            let x = &self.code.insns[q];
            if self.tests_case(q) {
                return true;
            }
            if x.target.is_some() {
                return false;
            }
            q += 1;
        }
        false
    }

    // ------------------------------------------------------------- try --

    fn try_op(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Flow {
        let ins = self.code.insns[i].clone();
        let Some(lc_pc) = ins.target else { return Flow::Next };
        let lc = self.idx(lc_pc);
        // handler shapes
        let mut finally_at: Option<usize> = None;
        let mut catch_part: Option<(usize, usize, usize)> = None; // (binding start, catch2 insn, handler2)
        let end_idx;
        match self.op_at(lc) {
            Some(Op::Gosub) if self.op_at(lc + 1) == Some(Op::Throw) => {
                finally_at = self.insn(lc).and_then(|x| x.target).map(|t| self.idx(t));
                end_idx = lc + 2;
            }
            Some(Op::Throw) => {
                end_idx = lc + 1;
            }
            _ => {
                // catch clause: binding code, then `catch L2`
                // (the handler may lie past `end` when a loop's back jump
                // precedes it, see `loop_handlers_end`)
                let c2 = (lc..self.code.insns.len()).find(|&k| self.code.insns[k].op == Op::Catch);
                let Some(c2) = c2 else {
                    out.push(Stmt::Comment("unrecognised try/catch".into()));
                    return Flow::Next;
                };
                let h2 = self.idx(self.code.insns[c2].target.unwrap_or(0));
                match self.op_at(h2) {
                    Some(Op::Gosub) if self.op_at(h2 + 1) == Some(Op::Throw) => {
                        finally_at = self.insn(h2).and_then(|x| x.target).map(|t| self.idx(t));
                        end_idx = h2 + 2;
                    }
                    _ => end_idx = h2 + 1,
                }
                if h2 <= c2 {
                    self.warn("the end of a catch clause is before it");
                }
                catch_part = Some((lc, c2, h2));
            }
        }
        // the finally block ends with `ret`
        let mut fin_end = None;
        let mut returns = false;
        // does it end with `break` or the like?
        let mut leaves = false;
        let mut try_end = end_idx;
        if let Some(fa) = finally_at {
            let d = self.depth.get(fa).copied().unwrap_or(-1);
            // A finally ending in break/continue has no ret. A later
            // handler can have the same depth, but is outside this block.
            let r = (fa..self.code.insns.len())
                .take_while(|&k| k == fa || !self.jump_srcs[k].iter().any(|&s| s < fa))
                .find(|&k| self.code.insns[k].op == Op::Ret && self.depth[k] == d);
            match r {
                Some(r) => {
                    returns = true;
                    fin_end = Some(r);
                    try_end = try_end.max(r + 1);
                }
                None => {
                    // the finally block never completes normally (it ends
                    // with return/throw): it extends to the first point
                    // reached from outside it, or to the end of the region
                    // (past the region: the handlers of a loop's last try)
                    let lim = if fa >= end { self.code.insns.len() } else { end };
                    let stop = (fa + 1..lim).find(|&k| self.jump_srcs[k].iter().any(|&s| s < fa)).unwrap_or(lim);
                    let done = lc.checked_sub(1).filter(|&g| self.op_at(g) == Some(Op::Goto) && self.depth[g] >= 0);
                    let done = done.and_then(|g| self.insn(g)?.target).map(|t| self.idx(t));
                    let next = self.finally_leaves(fa, stop, st.len());
                    // (what is before the end of the `try` block belongs to
                    // the `finally` block: it was copied there)
                    let stop = next.filter(|&k| k == stop || done != Some(stop)).unwrap_or(stop);
                    fin_end = Some(stop);
                    try_end = try_end.max(stop);
                }
            }
        }
        // The try block leaves over dead code (`if (1) { try {} catch {} }
        // else { ... }`: the compiler drops the test but not the branch).
        if let Some(g) = lc.checked_sub(1).map(|g| self.code.insns[g].clone()) {
            if let Some(t) = g.target.filter(|_| g.op == Op::Goto) {
                let ti = self.idx(t);
                let dead = |k: usize| self.jump_srcs[k].iter().all(|&s| s >= try_end && s < ti);
                if ti > try_end
                    && ti <= end
                    && t == self.code.insns.get(ti).map_or(0, |x| x.pc)
                    && (try_end..ti).all(dead)
                {
                    try_end = ti;
                }
            }
        }
        // A try statement that ends past the region (its handlers follow
        // the back jump of a loop): its normal completion is the region's
        // own exit, and jumps to `try_end` leave the region (`break`).
        let past_end = try_end >= end;
        let lend_pc = if past_end {
            self.exits.iter().rev().find(|x| x.0 == end).map_or_else(|| self.pc(end), |x| x.1)
        } else {
            self.pc(try_end)
        };
        // try block
        let mut body_st = st.clone();
        let m = self.mk(Mk::CatchOffset);
        self.push(&mut body_st, m);
        let mut body = Vec::new();
        let after_body = self.region_in((i + 1, lc), body_st, 0, lend_pc, &mut body);
        // catch clause
        let mut catch = None;
        let mut after_catch = None;
        if let Some((b0, c2, h2)) = catch_part {
            let mut cst = st.clone();
            let ex = self.sv(Expr::id("__exception"));
            let ex_id = ex.id;
            cst.push(ex);
            let mut bind_out = Vec::new();
            // binding: drop / store / destructuring
            let mut param = None;
            let bs = self.region(b0, c2, cst, &mut bind_out);
            if let Some(bs) = &bs {
                if bs.iter().any(|x| x.id == ex_id) {
                    // value not consumed (unusual)
                }
            }
            for s in bind_out {
                match s {
                    Stmt::Expr(Expr::Assign("", p, v)) if matches!(*v, Expr::Id(ref n) if n == "__exception") => {
                        param = Some(*p);
                    }
                    Stmt::Decl(_, mut d)
                        if d.len() == 1 && matches!(d[0].1, Some(Expr::Id(ref n)) if n == "__exception") =>
                    {
                        param = Some(d.remove(0).0);
                    }
                    other => catch.get_or_insert_with(|| (None, Vec::new())).1.push(other),
                }
            }
            let mut cbody: Vec<Stmt> = match catch.take() {
                Some((_, b)) => b,
                None => Vec::new(),
            };
            let mut cst2 = bs.unwrap_or_else(|| st.clone());
            let m = self.mk(Mk::CatchOffset);
            self.push(&mut cst2, m);
            after_catch = self.region_in((c2 + 1, h2), cst2, 0, lend_pc, &mut cbody);
            catch = Some((param, cbody));
        }
        // finally
        let mut finally = None;
        let mut label = None;
        if let (Some(fa), Some(fe)) = (finally_at, fin_end) {
            // the finally block runs with the completion value (or the
            // exception) and the return address on the stack
            let mut fst = st.clone();
            let deep = usize::try_from(self.depth[fa]).map_or(st.len() + 2, |d| d.max(st.len() + 1));
            for _ in st.len()..deep {
                let m = self.mk(Mk::RetAddr);
                self.push(&mut fst, m);
            }
            let mut fbody = Vec::new();
            let height = fst.len();
            let after = self.region(fa, fe, fst, &mut fbody);
            let falls = after.is_some();
            // it never completes normally: what looks like that is a jump
            // (a `ret` there can be that of a `finally` around this one)
            leaves = falls && !returns;
            if leaves {
                // (`return_undef` may leave values)
                let mut left = after.unwrap_or_default();
                let mut left = left.split_off(height.min(left.len()));
                self.cur = fe;
                self.flush_stack(&mut left, &mut fbody);
                // (only jumps lead to the end of a region after a `goto`)
                let exit = self.exits.last().filter(|x| x.0 == fe && self.op_at(fe - 1) == Some(Op::Goto));
                let to = exit.map_or_else(|| self.pc(fe), |x| x.1);
                let stmt = self.jump_stmt(to).unwrap_or_else(|| {
                    let l = self.new_label();
                    label = Some(l.clone());
                    Stmt::Break(Some(l))
                });
                fbody.push(stmt);
            }
            finally = Some(fbody);
        }
        if catch.is_none() && finally.is_none() {
            finally = Some(Vec::new());
        }
        let stmt = Stmt::Try(body, catch, finally);
        out.push(match label {
            Some(l) => Stmt::Labeled(l, Box::new(Stmt::Block(vec![stmt]))),
            None => stmt,
        });
        let reach = after_body.is_some() || after_catch.is_some() || leaves;
        if past_end {
            return if reach { Flow::Goto(end) } else { Flow::Stop };
        }
        if !reach {
            if try_end < end && !self.jump_srcs[try_end].is_empty() {
                return Flow::Goto(try_end);
            }
            if try_end >= end {
                return Flow::Stop;
            }
            return Flow::Stop;
        }
        Flow::Goto(try_end)
    }

    /// Where the `finally` block at `from`, which never completes normally,
    /// goes on with what follows the `try` statement: it takes the values of
    /// the statement (more than `height`) off the stack first.
    fn finally_leaves(&self, from: usize, stop: usize, height: usize) -> Option<usize> {
        let height = i32::try_from(height).ok()?;
        let k =
            (from + 1..=stop).find(|&k| self.op_at(k - 1) == Some(Op::Drop) && self.depth.get(k) == Some(&height))?;
        // not with a jump, which says where it goes, nor when it leaves a
        // statement around too
        let mut rest = self.code.insns[k..stop].iter().map(|x| x.op);
        if matches!(self.op_at(k), Some(Op::Goto)) || self.insn(k).is_some_and(|x| x.leaves()) {
            return None;
        }
        let more = rest.find(|op| !matches!(op, Op::CloseLoc | Op::Nop));
        if more == Some(Op::Drop) && rest.any(|op| op != Op::Drop) {
            return None;
        }
        let inside = |s: &usize| (from..k).contains(s);
        (!(k + 1..self.code.insns.len()).any(|t| self.jump_srcs[t].iter().any(inside))).then_some(k)
    }

    /// Region whose normal exit is a jump to `exit_pc`.
    fn region_exit(&mut self, start: usize, end: usize, st: Stack, exit_pc: u32, out: &mut Vec<Stmt>) -> Option<Stack> {
        self.exits.push((end, exit_pc));
        let r = self.region(start, end, st, out);
        self.exits.pop();
        r
    }
}

/// Effects of an expression statement found inside an expression.
struct Held {
    /// Position on the stack of the value that follows.
    height: usize,
    /// Where they would stand as statements.
    at: usize,
    effects: Vec<Expr>,
    /// Values below, evaluated before them.
    pending: Vec<u32>,
}

/// Do these statements do anything?  Those of the decompiler's own markers
/// (counters of spread arguments, ...) are folded away later.
fn has_effects(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Expr(e) => {
            let mut internal = false;
            super::passes::visit_expr(e, &mut |x| internal |= matches!(x, Expr::Internal(_)));
            !internal && !e.is_pure()
        }
        // `var x;` ahead of an inline assignment does nothing
        Stmt::Decl(_, ds) => ds.iter().any(|(_, init)| init.is_some()),
        _ => true,
    })
}

/// Does a `continue` in `body` lead to the next round of the loop `ctx`?
fn continues_loop(body: &[Stmt], ctx: &Brk) -> bool {
    super::passes::has_own_continue(body)
        || ctx.label.as_ref().is_some_and(|l| ctx.used_label && super::passes::continues_to(body, l))
}

/// Does a jump in `body` name the label?
fn names_label(body: &[Stmt], label: &str) -> bool {
    let mut found = false;
    super::passes::visit_nested(body, &mut |s| {
        found |= matches!(s, Stmt::Break(Some(l)) | Stmt::Continue(Some(l)) if l.ends_with(label));
    });
    found
}

/// Is there a `break label` in `s`?
fn breaks_to(s: &Stmt, label: &str) -> bool {
    let mut found = false;
    super::passes::visit_nested(std::slice::from_ref(s), &mut |s| {
        found |= matches!(s, Stmt::Break(Some(l)) if l == label);
    });
    found
}

/// Label only breaks owned by this loop. Nested switches and loops own theirs.
pub fn label_breaks(body: &mut [Stmt], label: &str) -> bool {
    let mut changed = false;
    for stmt in body {
        match stmt {
            Stmt::Break(None) => {
                *stmt = Stmt::Break(Some(label.to_owned()));
                changed = true;
            }
            Stmt::If(_, a, b) => {
                changed |= label_breaks(a, label);
                if let Some(b) = b {
                    changed |= label_breaks(b, label);
                }
            }
            Stmt::Try(a, b, f) => {
                changed |= label_breaks(a, label);
                if let Some((_, b)) = b {
                    changed |= label_breaks(b, label);
                }
                if let Some(f) = f {
                    changed |= label_breaks(f, label);
                }
            }
            Stmt::Block(b) => changed |= label_breaks(b, label),
            Stmt::Labeled(_, s) => changed |= label_breaks(std::slice::from_mut(s.as_mut()), label),
            _ => {}
        }
    }
    changed
}

fn assign_stmt(name: &str, e: Expr) -> Stmt {
    Stmt::Expr(Expr::Assign("", Box::new(Pattern::Target(Box::new(Expr::id(name)))), Box::new(e)))
}

fn seq_of(stmts: Vec<Stmt>, last: Expr) -> Expr {
    let mut v: Vec<Expr> = stmts
        .into_iter()
        .filter_map(|s| match s {
            Stmt::Expr(e) => Some(e),
            _ => None,
        })
        .collect();
    // `(x = y, x)` -> `x = y`
    if let Some(Expr::Assign(_, t, _)) = v.last() {
        if matches!(&**t, Pattern::Target(te) if **te == last) && matches!(last, Expr::Id(_)) {
            return if v.len() == 1 { v.pop().unwrap() } else { Expr::Seq(v) };
        }
    }
    v.push(last);
    if v.len() == 1 {
        v.pop().unwrap()
    } else {
        Expr::Seq(v)
    }
}

fn same_ids(a: &[SVal], b: &[SVal]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.id == y.id)
}

/// Negation of an expression used only for its truthiness: `!!x` is `x`.
pub fn negate_cond(e: Expr) -> Expr {
    match e {
        Expr::Unary(UnOp::Not, inner) => *inner,
        Expr::Logical(LogOp::And, a, b) => {
            Expr::Logical(LogOp::Or, Box::new(negate_cond(*a)), Box::new(negate_cond(*b)))
        }
        Expr::Logical(LogOp::Or, a, b) => {
            Expr::Logical(LogOp::And, Box::new(negate_cond(*a)), Box::new(negate_cond(*b)))
        }
        e => negate(e),
    }
}

/// Is `this` the object that the member `e` is read from?
fn is_base_of(this: &Expr, e: &Expr) -> bool {
    let (Expr::Member { obj, .. } | Expr::Index { obj, .. } | Expr::Private { obj, .. }) = e else { return false };
    (**obj == *this || matches!(**obj, Expr::Super) && *this == Expr::This) && this.is_pure()
}

/// Mark the link of `chain` whose base is `base` as optional (`?.`).
pub fn make_optional(chain: &Expr, base: &Expr) -> Option<Expr> {
    let mut e = match chain {
        Expr::OptChain(inner) => (**inner).clone(),
        other => other.clone(),
    };
    // (one chain, not a chain inside another)
    fn open(e: &mut Expr) {
        if let Expr::OptChain(inner) = e {
            *e = std::mem::replace(&mut **inner, Expr::This);
        }
    }
    fn walk(e: &mut Expr, base: &Expr) -> bool {
        match e {
            Expr::Member { obj, optional, .. }
            | Expr::Index { obj, optional, .. }
            | Expr::Private { obj, optional, .. } => {
                if **obj != *base {
                    open(obj);
                }
                if **obj == *base {
                    *optional = true;
                    return true;
                }
                walk(obj, base)
            }
            Expr::Call { callee, args, optional } => {
                // `a.b?.(x)`, which calls with `a` as `this`
                if let (Expr::Member { obj, name, .. }, Some(this)) = (&**callee, args.first()) {
                    if **obj == *base && name.eq_str("call") && is_base_of(this, base) {
                        args.remove(0);
                        **callee = base.clone();
                    }
                }
                if **callee == *base {
                    *optional = true;
                    return true;
                }
                open(callee);
                walk(callee, base)
            }
            _ => false,
        }
    }
    if walk(&mut e, base) {
        Some(e)
    } else {
        None
    }
}

fn mentions_any(e: &Expr, names: &[String]) -> bool {
    if names.is_empty() {
        return false;
    }
    let s = super::printer::print_expr(e);
    names.iter().any(|n| {
        s.match_indices(n.as_str()).any(|(p, _)| {
            let before = s[..p].chars().next_back();
            let after = s[p + n.len()..].chars().next();
            let ok = |c: Option<char>| c.map_or(true, |c| !(c.is_alphanumeric() || c == '_' || c == '$'));
            ok(before) && ok(after) && before != Some('.')
        })
    })
}

/// Does `e` contain `x` as a subexpression?
fn contains_expr(e: &Expr, x: &Expr) -> bool {
    let mut hit = false;
    super::passes::visit_expr(e, &mut |y| hit |= y == x);
    hit
}

/// Does the condition `c` test the value `x`?
fn tests(c: &Expr, x: &Expr) -> bool {
    contains_expr(c, x) || contains_expr(c, &negate(x.clone()))
}

/// Test the variable `tmp`, which holds the value `x`, in the condition `c`.
fn replace_tested(c: &mut Expr, x: &Expr, tmp: &str) {
    replace_expr(c, x, &Expr::id(tmp));
    replace_expr(c, &negate(x.clone()), &negate(Expr::id(tmp)));
}

/// Replace every occurrence of `x` in `e` with `by`.
pub fn replace_expr(e: &mut Expr, x: &Expr, by: &Expr) {
    if e == x {
        *e = by.clone();
        return;
    }
    super::passes::visit_expr_mut(e, &mut |y| {
        if y == x {
            *y = by.clone();
            true
        } else {
            false
        }
    });
}
