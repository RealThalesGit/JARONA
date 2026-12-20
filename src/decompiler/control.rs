//! Control-flow reconstruction: regions, conditionals, loops, switch and
//! try statements.

use super::ast::*;
use super::engine::*;
use super::exec::Flow;
use crate::bytecode::opcodes::Op;

/// A `case` test and the pc of its body.
type CaseTest = (Expr, u32);
/// Tests of a group, index after the group, pc when every test fails.
type CaseGroup = (Vec<CaseTest>, usize, u32);

const MAX_REGION_DEPTH: usize = 400;
const MAX_STEPS: u64 = 3_000_000;

/// Saved engine state for speculative decompilation.
struct Snapshot {
    declared: Vec<bool>,
    declared_globals: std::collections::HashSet<String>,
    consumed: std::collections::HashSet<u32>,
    pats: Vec<PatBuild>,
    classes: Vec<ClassBuild>,
    loop_bind: Vec<Option<ForBinding>>,
    ctxs: Vec<Brk>,
    label_count: u32,
    warnings: usize,
    funcs: usize,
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

    /// Like `try_pure`, but the code may have side effects, as long as they
    /// are expression statements (they become a comma expression).
    fn try_seq(&mut self, start: usize, end: usize, st: &Stack) -> Option<(Stack, Vec<Expr>)> {
        let snap = self.save();
        let mut scratch = Vec::new();
        let r = self.region(start, end, st.clone(), &mut scratch);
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
        let end = end.min(self.code.insns.len());
        let mut st = st;
        let mut i = start;
        let mut guard = 0usize;

        loop {
            guard += 1;
            self.steps += 1;
            if i >= end || guard > 200_000 || self.steps > MAX_STEPS {
                break Some(st);
            }
            self.cur = i;
            // loops
            if !self.active_loops.contains(&i) {
                if let Some(b) = self.find_backedge(i, end) {
                    match self.do_loop(i, b, end, st.clone(), out) {
                        Some((next, s2)) => {
                            st = s2;
                            i = next;
                            continue;
                        }
                        None => {
                            if let Some(n) = self.resume_after_stop(b, end) {
                                i = n;
                                continue;
                            }
                            break None;
                        }
                    }
                }
            }
            let flow = match self.idiom(i, end, &mut st, out) {
                Some(f) => f,
                None => self.step(i, end, &mut st, out),
            };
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
                Flow::Stop => match self.resume_after_stop(i, end) {
                    Some(n) => i = n,
                    None => break None,
                },
            }
        }
    }

    /// After a terminator at `i`, is there reachable code left in the
    /// region (jumped to from elsewhere)?
    fn resume_after_stop(&mut self, i: usize, end: usize) -> Option<usize> {
        let _ = (i, end);
        None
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
                let innermost = k == n - 1;
                let label = if innermost { None } else { Some(self.ctx_label(k)) };
                return Some(Stmt::Break(label));
            }
            if c.is_loop && c.cont_pc.is_some_and(|b| self.same_target(b, target)) {
                let innermost_loop = self.ctxs[k + 1..].iter().all(|x| !x.is_loop);
                let label = if innermost_loop { None } else { Some(self.ctx_label(k)) };
                return Some(Stmt::Continue(label));
            }
        }
        None
    }

    /// A jump with no structured meaning: `break`/`continue`, or `return;`
    /// when it lands on `return_undef` (jump threading leaves those).
    fn jump_or_return(&mut self, target: u32) -> Option<Stmt> {
        self.jump_stmt(target).or_else(|| self.lands_on_return(target).then_some(Stmt::Return(None)))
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
        if self.same_target(self.pc(end), target) {
            return true;
        }
        self.exits.last().is_some_and(|&(e, pc)| e == end && self.same_target(pc, target))
    }

    // ------------------------------------------------------------ goto --

    fn goto_op(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Flow {
        let ins = self.code.insns[i].clone();
        let Some(t) = ins.target else { return Flow::Next };
        let ti = self.idx(t);
        if ti == i + 1 {
            return Flow::Next;
        }
        // Out-of-line initialiser: goto A; ...; A: <init>; goto i+1
        if ti > i + 1 && ti < end {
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
        if let Some(s) = self.jump_stmt(t) {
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
        out.push(Stmt::Comment(format!("goto 0x{t:04x} (unstructured)")));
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
        if before.op != Op::Goto {
            return None;
        }
        let d = before.target?;
        if d < self.pc(k + 1) {
            return None;
        }
        let s1 = self.region_nested(ai, k, st.clone(), out)?;
        let s2 = self.region_nested(i + 1, ai - 1, s1, out)?;
        *st = s2;
        Some(Flow::Goto(self.idx(d)))
    }

    /// Run a sub-region whose code is not part of a loop header search of
    /// the enclosing region.
    fn region_nested(&mut self, start: usize, end: usize, st: Stack, out: &mut Vec<Stmt>) -> Option<Stack> {
        self.region(start, end, st, out)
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
                if k > j && self.jump_srcs[k].iter().any(|&s| s < j || s > k) {
                    ok = false;
                    break;
                }
                if matches!(x.op, Op::Return | Op::ReturnUndef | Op::Throw | Op::ReturnAsync) {
                    break;
                }
                if let Some(t) = x.target {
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
                        if inner_max == 0 && k > j {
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
            if self.jump_srcs[j].iter().any(|&s| s != i && (s < j || s > k)) {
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
                None if self.is_value_join(target) => match self.try_seq(j, k, st) {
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
        let mut s2 = match self.try_pure(j, k, st) {
            Some(s2) => s2,
            None => {
                self.restore(snap);
                return None;
            }
        };
        if s2.len() != st.len() + 1 || !same_ids(&s2[..st.len()], st) {
            self.restore(snap);
            return None;
        }
        let c2 = s2.pop()?;
        self.consumed.insert(c2.id);
        self.rdepth += 1;
        let (g, gt, gj, _) = self.cond_chain(k, end, c2, st);
        self.rdepth -= 1;
        if gj <= k || gj > end {
            self.restore(snap);
            return None;
        }
        let gend = self.pc(gj);
        if target == gend {
            return Some((Expr::Logical(LogOp::Or, Box::new(negate_cond(ft.clone())), Box::new(g)), gt, gj));
        }
        if self.same_target(gt, target) {
            return Some((Expr::Logical(LogOp::And, Box::new(ft.clone()), Box::new(g)), gt, gj));
        }
        self.restore(snap);
        None
    }

    fn cond_jump(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Flow {
        let ins = self.code.insns[i].clone();
        let c = self.pop(st);
        // out-of-line default initialiser:
        //   x; dup; is_undefined; if_true A; X: ...; goto D; A: drop; INIT; goto X
        if ins.op == Op::IfTrue {
            if let Some(f) = self.relocated_default(i, end, &c, st, out) {
                return f;
            }
        }
        self.consumed.insert(c.id);
        let (ft, t, j, raw) = self.cond_chain(i, end, c, st);
        let ti = self.idx(t);
        let end_pc = self.pc(end);
        let forward_inside = t > self.pc(i) && t <= end_pc;
        let tix = if forward_inside {
            ti
        } else if t > end_pc && self.is_region_exit(t, end) {
            end
        } else {
            // break / continue / unstructured
            match self.jump_or_return(t) {
                Some(s) => out.push(Stmt::If(negate(ft), vec![s], None)),
                None => {
                    out.push(Stmt::If(negate(ft), vec![Stmt::Comment(format!("goto 0x{t:04x} (unstructured)"))], None))
                }
            }
            return Flow::Goto(j);
        };
        if tix < j {
            let s = self.jump_or_return(t).unwrap_or_else(|| Stmt::Comment(format!("goto 0x{t:04x} (unstructured)")));
            out.push(Stmt::If(negate(ft), vec![s], None));
            return Flow::Goto(j);
        }
        // else branch?
        let mut else_range = None;
        if tix > j {
            let last = &self.code.insns[tix - 1];
            if last.op == Op::Goto {
                if let Some(e) = last.target {
                    let ei = self.idx(e);
                    if e > self.pc(tix) && ei <= end && !(ei == end && !self.is_region_exit(e, end)) {
                        else_range = Some((tix, ei));
                    } else if e > end_pc && self.is_region_exit(e, end) && tix < end {
                        else_range = Some((tix, end));
                    }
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
        let merged = self.merge(ft, raw, then_out, then_st, else_out, else_st, st.len(), out);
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

    /// See `cond_jump`: the join point of a then branch [j, tix) that does
    /// not fall through, entered at `i`.
    fn then_join(&self, i: usize, j: usize, tix: usize, end: usize) -> Option<(usize, u32)> {
        let last = &self.code.insns[tix - 1];
        let jpc = self.pc(j);
        let tpc = self.pc(tix);
        // ends with throw/return, or with the back jump of a loop inside it
        let back = last.op == Op::Goto && last.target.is_some_and(|t| t >= jpc && t < tpc);
        if !back && !matches!(last.op, Op::Throw | Op::Return | Op::ReturnUndef | Op::ReturnAsync) {
            return None;
        }
        let mut join = None;
        for x in &self.code.insns[j..tix] {
            if !matches!(x.op, Op::Goto | Op::IfTrue | Op::IfFalse) {
                continue;
            }
            let Some(t) = x.target else { continue };
            if t <= tpc {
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

    /// Would a jump to `t` be a break/continue? (no side effects)
    fn jump_stmt_peek(&self, t: u32) -> bool {
        self.ctxs.iter().any(|c| {
            c.break_pc.is_some_and(|b| self.same_target(b, t))
                || (c.is_loop && c.cont_pc.is_some_and(|b| self.same_target(b, t)))
        })
    }

    /// Combine the two branches of a conditional.
    #[allow(clippy::too_many_arguments)]
    fn merge(
        &mut self,
        ft: Expr,
        raw: Option<(SVal, bool)>,
        mut then_out: Vec<Stmt>,
        then_st: Option<Stack>,
        mut else_out: Vec<Stmt>,
        else_st: Option<Stack>,
        base_len: usize,
        out: &mut Vec<Stmt>,
    ) -> Option<Stack> {
        let _ = base_len;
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
                        let e = self.cond_value(&ft, raw.as_ref(), (&ts[k], a), (&es[k], b));
                        res[k] = self.sv(e);
                    }
                    return Some(res);
                }
                // general case: temporaries
                for &k in &diff {
                    let tmp = self.new_tmp();
                    let a = self.materialize(ts[k].e.clone());
                    let b = self.materialize(es[k].e.clone());
                    then_out.push(assign_stmt(&tmp, a));
                    else_out.push(assign_stmt(&tmp, b));
                    res[k] = self.sv(Expr::Id(tmp));
                }
                self.emit_if(ft, then_out, else_out, out);
                Some(res)
            }
        }
    }

    /// `cond ? a : b` with the usual short-circuit recognitions.
    fn cond_value(&mut self, ft: &Expr, raw: Option<&(SVal, bool)>, then: (&SVal, Expr), els: (&SVal, Expr)) -> Expr {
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
            return logical_or_assign(LogOp::Or, c, fv);
        }
        if cid == Some(f_id) {
            return logical_or_assign(LogOp::And, c, tv);
        }
        // a ?? b and optional chains
        if let Expr::Bin(BinOp::Eq, x, n) = &c {
            if **n == Expr::Null {
                if fv == **x {
                    return logical_or_assign(LogOp::Nullish, (**x).clone(), tv);
                }
                if tv == Expr::Undefined {
                    if let Some(chain) = make_optional(&fv, x) {
                        return Expr::OptChain(Box::new(chain));
                    }
                }
                // delete a?.b
                if tv == Expr::Bool(true) {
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
        if tv == fv && c.is_pure() {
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
        if before.op != Op::Goto {
            return None;
        }
        let d = before.target?;
        if d < self.pc(k + 1) {
            return None;
        }
        // the value tested is on top of the stack
        let v = st.pop()?;
        let mut s1 = st.clone();
        let s1r = self.region_nested(a + 1, k, s1.clone(), out)?;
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
        let s3 = self.region_nested(i + 1, a - 1, s2, out)?;
        *st = s3;
        Some(Flow::Goto(self.idx(d)))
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
        best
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
        // catch handlers of a `try` in the body may be placed after the
        // back jump: they belong to the loop, which then exits after them
        let mut after = if back.op == Op::Goto { self.loop_handlers_end(h, b) } else { b + 1 };
        // code after the back jump that only the loop reaches, followed by
        // the loop exit (`switch (...) {...} break;` of flattened code)
        let tail = if back.op == Op::Goto && after == b + 1 { self.loop_tail(h, b) } else { None };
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
        let r = if back.op == Op::Goto {
            self.while_loop(h, b, exit_pc, tail.is_some(), st, out)
        } else {
            self.do_while_loop(h, b, exit_pc, back.op == Op::IfTrue, st, out)
        };
        self.active_loops.pop();
        let _ = end;
        r.map(|s| (after, s))
    }

    /// The loop with header `h` and back jump `b` exits (header condition)
    /// past code that follows `b` and is entered only from inside the
    /// loop: returns the index of that exit.
    fn loop_tail(&self, h: usize, b: usize) -> Option<usize> {
        let mut k = h;
        while k < b {
            let x = &self.code.insns[k];
            if x.target.is_some() || matches!(x.op, Op::Return | Op::ReturnUndef | Op::Throw | Op::ReturnAsync) {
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

    /// End of the catch handlers that directly follow the back jump `b` of
    /// the loop with header `h` and are entered only from inside the loop.
    fn loop_handlers_end(&self, h: usize, b: usize) -> usize {
        let n = self.code.insns.len();
        let mut e = b + 1;
        while e < n {
            let epc = self.pc(e);
            let handler = (h..b).any(|k| self.code.insns[k].op == Op::Catch && self.code.insns[k].target == Some(epc));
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
                if ti > body_start && ti < b && t > self.code.insns[k].pc {
                    cands.push(ti);
                }
            }
        }
        // `body; close_loc x; update; goto test` (for-let loops)
        if cands.is_empty() {
            let only_backedge = self.jump_srcs.get(h).is_some_and(|v| v.iter().all(|&s| s == b || s < h));
            if !only_backedge {
                // a `continue` jumps to the header: keep a while loop
            } else if let Some(c) = (body_start..b).rev().find(|&k| self.code.insns[k].op == Op::CloseLoc) {
                if c + 1 < b {
                    cands.push(c);
                }
            }
        }
        cands.sort_unstable();
        cands.dedup();
        for u in cands {
            // straight-line code with no other entry
            let ok = (u..b).all(|k| {
                let x = &self.code.insns[k];
                x.target.is_none()
                    && !matches!(x.op, Op::Return | Op::ReturnUndef | Op::Throw | Op::ReturnAsync | Op::Ret)
                    && (k == u || self.jump_srcs[k].is_empty())
            });
            if ok && self.depth.get(u) == self.depth.get(b) {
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
        tail: bool,
        st: Stack,
        out: &mut Vec<Stmt>,
    ) -> Option<Stack> {
        // condition at the top?
        let mut cond: Option<Expr> = None;
        let mut body_start = h;
        let mut k = h;
        while k < b {
            let x = &self.code.insns[k];
            if x.target.is_some() || matches!(x.op, Op::Return | Op::ReturnUndef | Op::Throw | Op::ReturnAsync) {
                break;
            }
            k += 1;
        }
        if k < b && matches!(self.code.insns[k].op, Op::IfFalse | Op::IfTrue) {
            let x = self.code.insns[k].clone();
            let t = x.target.unwrap_or(0);
            if self.same_target(t, exit_pc) || t == exit_pc {
                if let Some(mut s) = self.try_pure(h, k, &st) {
                    if s.len() == st.len() + 1 {
                        let c = s.pop().unwrap();
                        self.consumed.insert(c.id);
                        // condition chain (&&, ||)
                        let (ft, t2, next, _) = self.cond_chain(k, b, c, &s);
                        if self.same_target(t2, exit_pc) {
                            cond = Some(ft);
                            body_start = next;
                        }
                    }
                }
            }
        }
        let update = if tail { None } else { self.find_update(h, body_start, b) };
        let cont_pc = match update {
            Some(u) => self.pc(u),
            None => self.pc(h),
        };
        self.ctxs.push(Brk {
            break_pc: Some(exit_pc),
            cont_pc: Some(cont_pc),
            label: None,
            used_label: false,
            is_loop: true,
        });
        let mut body = Vec::new();
        if tail {
            // the body runs on past the back jump; falling off its end
            // leaves the loop
            let body_end = self.idx(exit_pc);
            if self.region_exit(body_start, body_end, st.clone(), exit_pc, &mut body).is_some() {
                body.push(Stmt::Break(None));
            }
        } else {
            let body_end = update.unwrap_or(b);
            let _ = self.region_exit(body_start, body_end, st.clone(), cont_pc, &mut body);
        }
        let mut upd = None;
        if let Some(u) = update {
            let mut us = Vec::new();
            let _ = self.region(u, b, st.clone(), &mut us);
            let exprs: Vec<Expr> = us
                .into_iter()
                .filter_map(|s| match s {
                    Stmt::Expr(e) => Some(e),
                    _ => None,
                })
                .collect();
            if !exprs.is_empty() {
                upd = Some(if exprs.len() == 1 { exprs.into_iter().next().unwrap() } else { Expr::Seq(exprs) });
            }
        }
        let ctx = self.ctxs.pop().unwrap();
        let stmt = match upd {
            Some(u) => Stmt::For(None, cond, Some(u), body),
            None => Stmt::While(cond.unwrap_or(Expr::Bool(true)), body),
        };
        out.push(self.wrap_label(ctx, stmt));
        Some(st)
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
            for k in c..b {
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
                    if ti < c && ti >= h && k != b {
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
        let cont_pc = self.pc(c);
        self.ctxs.push(Brk {
            break_pc: Some(exit_pc),
            cont_pc: Some(cont_pc),
            label: None,
            used_label: false,
            is_loop: true,
        });
        let mut body = Vec::new();
        let declared_before = self.declared.clone();
        let body_st = self.region_exit(h, c, st.clone(), cont_pc, &mut body);
        let mut cond_stmts = Vec::new();
        let cond = match body_st {
            Some(bs) => {
                let r = self.region(c, b, bs.clone(), &mut cond_stmts);
                match r {
                    Some(mut s) if s.len() == st.len() + 1 => {
                        let cv = s.pop().unwrap();
                        let e = self.materialize(cv.e);
                        Some(if jump_if_true { e } else { negate(e) })
                    }
                    _ => None,
                }
            }
            None => None,
        };
        let ctx = self.ctxs.pop().unwrap();
        // variables declared in the body cannot be used in the condition
        let body_decls: Vec<String> = (0..self.declared.len())
            .filter(|&k| self.declared[k] && !declared_before[k])
            .map(|k| self.env.vardef_names[k].clone())
            .collect();
        let stmt = match cond {
            Some(cnd) if cond_stmts.is_empty() && !mentions_any(&cnd, &body_decls) => Stmt::DoWhile(body, cnd),
            Some(cnd) => {
                body.extend(cond_stmts);
                body.push(Stmt::If(negate(cnd), vec![Stmt::Break(None)], None));
                Stmt::While(Expr::Bool(true), body)
            }
            None => {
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
            break_pc: Some(break_pc),
            cont_pc: Some(next_pc),
            label: None,
            used_label: false,
            is_loop: true,
        });
        let mut body = Vec::new();
        self.active_loops.push(i + 2);
        let _ = self.region_exit(i + 2, ni, body_st, next_pc, &mut body);
        self.active_loops.pop();
        let ctx = self.ctxs.pop().unwrap();
        let binding = self.loop_bind[slot]
            .clone()
            .unwrap_or(ForBinding { decl: Some(DeclKind::Const), pat: Pattern::Target(Box::new(Expr::id("_unused"))) });
        let stmt = if is_in { Stmt::ForIn(binding, obj_e, body) } else { Stmt::ForOf(binding, obj_e, body, is_await) };
        out.push(self.wrap_label(ctx, stmt));
        Some(Flow::Goto(close + 1))
    }

    // ---------------------------------------------------------- idioms --

    pub fn idiom(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        let ins = self.code.insns[i].clone();
        match ins.op {
            Op::ForInStart | Op::ForOfStart | Op::ForAwaitOfStart => {
                if let Some(f) = self.yield_star(i, st) {
                    return Some(f);
                }
                self.for_in_of(i, end, st, out)
            }
            Op::ArrayFrom if ins.arg == 0 => self.array_rest(i, st),
            Op::GetVarRef | Op::GetVarRefCheck | Op::GetLoc | Op::GetLocCheck => self.fields_init_call(i),
            Op::Dup => self.switch_op(i, end, st, out),
            Op::PushThis if i == 0 && self.role == Role::Module => self.module_prologue(end, st, out),
            Op::CallMethod => self.static_init_call(&ins, st),
            _ => None,
        }
    }

    /// `dup; fclosure; set_home_object; call_method 0` on a class: static
    /// field initialiser.
    fn static_init_call(&mut self, ins: &crate::bytecode::insn::Insn, st: &mut Stack) -> Option<Flow> {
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
            let k = self.store_func(*fd);
            self.classes[c].static_init.push(k);
        }
        self.push(st, Expr::Undefined);
        Some(Flow::Next)
    }

    /// `push_this; if_false L; <hoisted definitions>; return_undef; L:`
    fn module_prologue(&mut self, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        let x = self.insn(1)?.clone();
        if x.op != Op::IfFalse {
            return None;
        }
        let l = self.idx(x.target?);
        let _ = self.region(2, l, st.clone(), out);
        let _ = end;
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
        let ops: Vec<&crate::bytecode::insn::Insn> = (i + 1..i + 10).filter_map(|k| self.insn(k)).collect();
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
        let ops: Vec<Op> = (i + 1..i + 5).filter_map(|k| self.op_at(k)).collect();
        if ops != [Op::Drop, Op::Undefined, Op::Undefined, Op::IteratorNext] {
            return None;
        }
        // first if_true after iterator_next leads to the end sequence
        let k = (i + 5..self.code.insns.len()).find(|&k| self.code.insns[k].op == Op::IfTrue)?;
        let ln = self.idx(self.code.insns[k].target?);
        let tail: Vec<Op> = (ln..ln + 4).filter_map(|k| self.op_at(k)).collect();
        if tail != [Op::GetField, Op::Nip, Op::Nip, Op::Nip] {
            return None;
        }
        let v = self.popx(st);
        self.push(st, Expr::Yield(Some(Box::new(v)), true));
        Some(Flow::Goto(ln + 4))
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
                return None;
            }
            // find strict_eq followed by a conditional jump
            let mut q = j + 1;
            while q < end
                && !(self.code.insns[q].op == Op::StrictEq
                    && matches!(self.op_at(q + 1), Some(Op::IfTrue | Op::IfFalse)))
            {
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
            if s2.len() != st.len() + 2 {
                return None;
            }
            let v = s2.pop()?;
            let ve = self.materialize(v.e);
            let jmp = self.code.insns[q + 1].clone();
            let t = jmp.target?;
            if jmp.op == Op::IfTrue {
                tests.push((ve, t));
                j = q + 2;
                continue;
            }
            // if_false: the body follows
            let body_pc = self.pc(q + 2);
            for x in tests.iter_mut() {
                let _ = x;
            }
            tests.push((ve, body_pc));
            return Some((tests, q + 2, t));
        }
    }

    pub fn switch_op(&mut self, i: usize, end: usize, st: &mut Stack, out: &mut Vec<Stmt>) -> Option<Flow> {
        if st.is_empty() {
            return None;
        }
        let ins = self.code.insns[i].clone();
        let d_depth = st.len();
        let mut groups: Vec<(usize, Vec<CaseTest>, usize)> = Vec::new();
        let mut default_first: Option<usize> = None;
        let first_group = if ins.op == Op::Goto {
            let t = self.idx(ins.target?);
            default_first = Some(i + 1);
            t
        } else {
            i
        };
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
        let mut brk = None;
        for q in start_scan..end {
            let x = &self.code.insns[q];
            if x.op == Op::Drop
                && self.depth[q] as usize == d_depth
                && x.pc >= max_t
                && q > groups.last().map(|g| g.2).unwrap_or(i)
            {
                let in_group = groups.iter().any(|g| q >= g.0 && q < g.2);
                if !in_group {
                    brk = Some(q);
                    break;
                }
            }
            if let Some(t) = x.target {
                // break/continue of enclosing statements leave the switch
                if t > x.pc && !self.jump_stmt_peek(t) {
                    max_t = max_t.max(t);
                }
            }
        }
        // No `drop` of the discriminant: every clause leaves the switch by
        // return/throw (the optimiser removed the unreachable end).
        // Or the clauses jump straight to a `return_undef` with the
        // discriminant left on the stack (threaded jumps): that is the
        // `break` target.
        let ret_brk = if brk.is_none() && max_t > 0 && self.lands_on_return(max_t) {
            let r = self.idx(max_t);
            (r < end && r > groups.last().map(|g| g.2).unwrap_or(i)).then_some(r)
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
        let has_default = !self.same_target(fail_target, brk_pc) && fail_target != brk_pc;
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
        self.ctxs.push(Brk { break_pc: Some(brk_pc), cont_pc: None, label: None, used_label: false, is_loop: false });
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

    fn case_group_peek(&mut self, k: usize, end: usize) -> bool {
        // dup ... strict_eq if_*
        let mut q = k + 1;
        while q < end && q < k + 64 {
            let x = &self.code.insns[q];
            if x.op == Op::StrictEq && matches!(self.op_at(q + 1), Some(Op::IfTrue | Op::IfFalse)) {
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
                catch_part = Some((lc, c2, h2));
            }
        }
        // the finally block ends with `ret`
        let mut fin_end = None;
        let mut try_end = end_idx;
        if let Some(fa) = finally_at {
            let d = self.depth.get(fa).copied().unwrap_or(-1);
            let r = (fa..self.code.insns.len()).find(|&k| self.code.insns[k].op == Op::Ret && self.depth[k] == d);
            match r {
                Some(r) => {
                    fin_end = Some(r);
                    try_end = try_end.max(r + 1);
                }
                None => {
                    // the finally block never completes normally (it ends
                    // with return/throw): it extends to the first point
                    // reached from outside it, or to the end of the region
                    let stop = (fa + 1..end).find(|&k| self.jump_srcs[k].iter().any(|&s| s < fa)).unwrap_or(end);
                    fin_end = Some(stop);
                    try_end = try_end.max(stop);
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
        let after_body = self.region_exit(i + 1, lc, body_st, lend_pc, &mut body);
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
                    other => body_push_catch(&mut catch, other),
                }
            }
            let mut cbody: Vec<Stmt> = match catch.take() {
                Some((_, b)) => b,
                None => Vec::new(),
            };
            let mut cst2 = bs.unwrap_or_else(|| st.clone());
            let m = self.mk(Mk::CatchOffset);
            self.push(&mut cst2, m);
            after_catch = self.region_exit(c2 + 1, h2, cst2, lend_pc, &mut cbody);
            catch = Some((param, cbody));
        }
        // finally
        let mut finally = None;
        if let (Some(fa), Some(fe)) = (finally_at, fin_end) {
            let mut fst = st.clone();
            let m = self.mk(Mk::RetAddr);
            self.push(&mut fst, m);
            let mut fbody = Vec::new();
            let _ = self.region(fa, fe, fst, &mut fbody);
            finally = Some(fbody);
        }
        if catch.is_none() && finally.is_none() {
            finally = Some(Vec::new());
        }
        out.push(Stmt::Try(body, catch, finally));
        let reach = after_body.is_some() || after_catch.is_some();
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

    /// Region whose normal exit is a jump to `exit_pc`.
    fn region_exit(&mut self, start: usize, end: usize, st: Stack, exit_pc: u32, out: &mut Vec<Stmt>) -> Option<Stack> {
        self.exits.push((end, exit_pc));
        let r = self.region(start, end, st, out);
        self.exits.pop();
        r
    }
}

fn body_push_catch(catch: &mut Option<(Option<Pattern>, Vec<Stmt>)>, s: Stmt) {
    match catch {
        Some((_, b)) => b.push(s),
        None => *catch = Some((None, vec![s])),
    }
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
fn negate_cond(e: Expr) -> Expr {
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

/// `x || (x = y)` -> `x ||= y` etc.
fn logical_or_assign(op: LogOp, l: Expr, r: Expr) -> Expr {
    if let Expr::Assign("", t, v) = &r {
        if let Pattern::Target(te) = &**t {
            if **te == l {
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

/// Mark the link of `chain` whose base is `base` as optional (`?.`).
fn make_optional(chain: &Expr, base: &Expr) -> Option<Expr> {
    let mut e = match chain {
        Expr::OptChain(inner) => (**inner).clone(),
        other => other.clone(),
    };
    fn walk(e: &mut Expr, base: &Expr) -> bool {
        match e {
            Expr::Member { obj, optional, .. }
            | Expr::Index { obj, optional, .. }
            | Expr::Private { obj, optional, .. } => {
                if **obj == *base {
                    *optional = true;
                    return true;
                }
                if let Expr::OptChain(inner) = &**obj {
                    if **inner == *base {
                        let inner = (**inner).clone();
                        **obj = inner;
                        *optional = true;
                        return true;
                    }
                    let mut inner = (**inner).clone();
                    if walk(&mut inner, base) {
                        **obj = inner;
                        return true;
                    }
                    return false;
                }
                walk(obj, base)
            }
            Expr::Call { callee, optional, .. } => {
                if **callee == *base {
                    *optional = true;
                    return true;
                }
                if let Expr::OptChain(inner) = &**callee {
                    let mut inner = (**inner).clone();
                    if walk(&mut inner, base) {
                        **callee = inner;
                        return true;
                    }
                    return false;
                }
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
