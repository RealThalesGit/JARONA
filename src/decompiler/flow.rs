//! The order of the instructions, for code that no stock compiler laid out.
//!
//! The structure of the source (`if`, loops, `try`) is recognised by the
//! order QuickJS puts its instructions in.  Obfuscators and other compilers
//! change it.  This works on the decoded instructions, so that it is the same
//! for every release:
//! - [`clean`] undoes obfuscation, in programs that show signs of it:
//!   constants hidden in sums, conditions that are always true or always
//!   false, and statements that a variable puts in order ("flattening");
//! - [`other_orders`] gives equivalent code to try when a function has jumps
//!   that no statement stands for.

use super::dispatch::{compares_numbers, has_list, undo, Constants, STEP};
use crate::bytecode::insn::{Code, Insn};
use crate::bytecode::opcodes::{Fmt, Op};
use crate::bytecode::value::{Function, Program, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The instruction that each target is.
pub type Labels = HashMap<u32, usize>;

pub fn ins(op: Op, arg: i32) -> Insn {
    Insn { pc: 0, op, arg, atom: 0, arg2: 0, target: None }
}

fn jump(op: Op, target: u32) -> Insn {
    Insn { target: Some(target), ..ins(op, 0) }
}

const BINARY: [&str; 20] = [
    "add",
    "sub",
    "mul",
    "div",
    "mod",
    "pow",
    "shl",
    "sar",
    "shr",
    "and",
    "or",
    "xor",
    "lt",
    "lte",
    "gt",
    "gte",
    "eq",
    "neq",
    "strict_eq",
    "strict_neq",
];

/// Undo the obfuscation of the functions of `prog`, if it has any.
pub fn clean(prog: &mut Program) {
    let Program { atoms, values, big_endian: be, .. } = prog;
    let (atoms, be) = (&*atoms, *be);
    let mut roots = |work: &mut dyn FnMut(&mut Function, bool)| {
        for v in values.iter_mut() {
            match v {
                Value::Module(m) => each(&mut m.func, true, work),
                Value::Function(f) => each(f, true, work),
                _ => {}
            }
        }
    };
    let mut found = 0;
    roots(&mut |f, _| {
        if found < SIGNS && !f.unreadable {
            found += obfuscation(&Code::of(f, be).insns);
        }
    });
    if found >= SIGNS {
        roots(&mut |f, script| {
            if !f.unreadable {
                let constants = Constants { atoms, cpool: &f.cpool };
                f.clean = rewrite(f, be, |code, labels, captured| {
                    let ordered = simplify(code, labels, captured, &constants);
                    if ordered {
                        place_ends(code, labels, script);
                    }
                    ordered
                });
            }
        });
        return;
    }
    // (a list of strings, or two numbers, say nothing about the rest)
    roots(&mut |f, script| {
        if f.unreadable {
            return;
        }
        let constants = Constants { atoms, cpool: &f.cpool };
        let code = Code::of(f, be).insns;
        if has_list(&code, &constants) || compares_numbers(&code, 2) {
            let new = rewrite(f, be, |code, labels, captured| {
                let ordered = in_order(code, labels, captured, &constants);
                if ordered {
                    place_ends(code, labels, script);
                }
                ordered
            });
            f.clean = new.filter(|c| c.ordered);
        }
    });
}

/// `f` and those in it.  Is it a script?
fn each(f: &mut Function, script: bool, work: &mut dyn FnMut(&mut Function, bool)) {
    work(f, script);
    for v in &mut f.cpool {
        if let Value::Function(child) = v {
            each(child, false, work);
        }
    }
}

/// Someone may write `x != x`, once or twice.
const SIGNS: usize = 3;

/// Signs that no one writes: a variable that gets many large numbers and is
/// compared with them, statements in the order of a list, and a condition on a calculation with constants are enough, one with a variable
/// and itself is not.
fn obfuscation(code: &[Insn]) -> usize {
    let mut signs = 0;
    if compares_numbers(code, 4) {
        return SIGNS;
    }
    for (k, i) in code.iter().enumerate() {
        let calculated = |k: usize| k > 0 && BINARY.contains(&op_name(&code[k - 1]));
        if i.is_cond_jump() && calculated(k) {
            let from = k.saturating_sub(32);
            if let Some((at, _)) = value(&code[from..k], 0) {
                let constants = !code[from + at..k].iter().any(|i| op_name(i).starts_with("get_"));
                signs += if constants { SIGNS } else { 1 };
            }
        }
    }
    signs
}

/// `f` decoded, with the instructions that `change` makes of its own.  It tells
/// if it put statements in order.
fn rewrite(f: &Function, be: bool, change: impl Fn(&mut Vec<Insn>, &mut Labels, &[u16]) -> bool) -> Option<Code> {
    let (mut insns, mut labels, captured) = open(f, Code::of(f, be).insns)?;
    let ordered = change(&mut insns, &mut labels, &captured);
    close(insns, &labels, ordered)
}

/// The instructions of `f`, where its jumps go, and the variables that the
/// functions in it use.
fn open(f: &Function, insns: Vec<Insn>) -> Option<(Vec<Insn>, Labels, Vec<u16>)> {
    // (jumps out of the code, or into an instruction)
    let mut labels = Labels::new();
    for t in insns.iter().filter_map(|i| i.target) {
        let at = insns.binary_search_by_key(&t, |i| i.pc).ok()?;
        labels.insert(t, at);
    }
    let mut captured = Vec::new();
    for v in &f.cpool {
        if let Value::Function(child) = v {
            captured.extend(child.closure_vars.iter().filter(|v| v.is_local && !v.is_arg).map(|v| v.var_idx as u16));
        }
    }
    Some((insns, labels, captured))
}

fn close(mut insns: Vec<Insn>, labels: &Labels, ordered: bool) -> Option<Code> {
    for (k, i) in insns.iter_mut().enumerate() {
        i.pc = k as u32;
        if let Some(t) = i.target {
            i.target = Some(u32::try_from(*labels.get(&t)?).ok()?);
        }
    }
    let len = insns.len() as u32;
    Some(Code { insns, len, ordered })
}

/// Put in order what hides the statements of `f` one by one, and keep what is
/// `good`: the rest stays as it is.
pub fn order_some(prog: &Program, f: &Function, script: bool, mut good: impl FnMut(&Code) -> bool) {
    let constants = Constants { atoms: &prog.atoms, cpool: &f.cpool };
    let original = Code::original(f, prog.big_endian);
    let Some((mut code, mut labels, captured)) = open(f, original.insns) else { return };
    let limit = 8 * code.len() + 4096;
    let mut skip = Vec::new();
    for _ in 0..ROUNDS {
        let Some((v, new, new_labels)) = undo(&code, &labels, &captured, &constants, limit, &skip) else { return };
        let (mut whole, mut ends) = (new.clone(), new_labels.clone());
        place_ends(&mut whole, &mut ends, script);
        if close(whole, &ends, true).is_some_and(|c| good(&c)) {
            (code, labels) = (new, new_labels);
        } else {
            skip.push(v);
        }
    }
}

/// The code of `f` in other orders, from the closest to the original.  A
/// `script` can only end in one place: no statement says `return` there.
pub fn other_orders(f: &Function, be: bool, script: bool) -> impl Iterator<Item = Code> + '_ {
    type Way = fn(&mut Vec<Insn>, &mut Labels, bool);
    let ways: [Way; 4] = [
        |code, labels, _| {
            let dead: Vec<bool> = reached(code, labels).into_iter().map(|r| !r).collect();
            remove(code, labels, &dead);
        },
        |code, labels, script| {
            straighten(code, labels, script);
            exits_last(code, labels);
        },
        |code, labels, script| {
            straighten(code, labels, script);
            copy_exits(code, labels, script);
        },
        |code, labels, script| {
            straighten(code, labels, script);
            copy_exits(code, labels, script);
            if let Some(new) = reorder(code, labels, &[], None, 8 * code.len() + 4096) {
                (*code, *labels) = new;
            }
            close_handlers(code, labels);
            place_ends(code, labels, script);
        },
    ];
    ways.into_iter().filter_map(move |way| {
        rewrite(f, be, |code, labels, _| {
            way(code, labels, script);
            false
        })
    })
}

/// Largest end of a function that is copied to where it is jumped to.
const SHORT: usize = 12;

/// The instructions from `at` to the end of the function, if they are few and
/// nothing else can happen on the way.
fn exit_at(code: &[Insn], at: usize) -> Option<&[Insn]> {
    let n = code[at..].iter().take(SHORT).position(|i| i.target.is_some() || i.leaves() || i.op == Op::Ret)?;
    code[at + n].leaves().then(|| &code[at..=at + n])
}

fn returns(i: &Insn) -> bool {
    matches!(i.op, Op::Return | Op::ReturnUndef | Op::ReturnAsync)
}

/// How many instructions jump to each place.
fn uses_of(code: &[Insn], labels: &Labels) -> HashMap<usize, usize> {
    let mut uses = HashMap::new();
    for at in code.iter().filter_map(|i| i.target).filter_map(|t| labels.get(&t)) {
        *uses.entry(*at).or_default() += 1;
    }
    uses
}

/// Bring what a `goto` leads to back to it: the end of the function, or the
/// removal of a value (after `finally`).
fn straighten(code: &mut Vec<Insn>, labels: &mut Labels, script: bool) {
    let mut uses = uses_of(code, labels);
    let mut k = 0;
    while k < code.len() {
        let at = code[k].target.filter(|_| code[k].op == Op::Goto).and_then(|t| labels.get(&t)).copied();
        k += 1;
        let Some(at) = at.filter(|at| *at < code.len()) else { continue };
        let entered = at > 0 && !(code[at - 1].leaves() || matches!(code[at - 1].op, Op::Goto | Op::Ret));
        if code[at].leaves() && !(script && returns(&code[at])) {
            code[k - 1] = code[at].clone();
        } else if code[at].op == Op::Drop && code.get(at + 1).is_some_and(|i| i.op == Op::IteratorClose) && entered {
            // two loops have the same end
            code.splice(k - 1..k - 1, [ins(Op::Drop, 0), ins(Op::IteratorClose, 0)]);
            for l in labels.values_mut().filter(|l| **l >= k) {
                *l += 2;
            }
            let fresh = labels.keys().max().map_or(0, |l| l + 1);
            labels.insert(fresh, if at >= k { at + 4 } else { at + 2 });
            code[k + 1].target = Some(fresh);
            k += 2;
            uses = uses_of(code, labels);
        } else if code[at].op == Op::Drop && !entered && uses.get(&at) == Some(&1) {
            // (the label is that of this jump only)
            let t = code[k - 1].target;
            code.insert(k - 1, ins(Op::Drop, 0));
            for l in labels.values_mut().filter(|l| **l >= k) {
                *l += 1;
            }
            if let Some(l) = t.and_then(|t| labels.get_mut(&t)) {
                *l += 1;
            }
            uses = uses_of(code, labels);
        }
    }
    compact(code, labels);
}

/// Move the ends of the function that several places jump to after the rest.
fn exits_last(code: &mut Vec<Insn>, labels: &mut Labels) {
    let uses = uses_of(code, labels);
    let mut fresh = labels.keys().max().map_or(0, |l| l + 1);
    // (from, to) of what moves
    let mut ends: Vec<(usize, usize)> = Vec::new();
    for at in 1..code.len() {
        if uses.contains_key(&at) {
            if let Some(end) = exit_at(code, at).filter(|e| at + e.len() < code.len()) {
                if (at + 1..at + end.len()).all(|k| !uses.contains_key(&k)) {
                    ends.push((at, at + end.len()));
                }
            }
        }
    }
    let (mut out, mut tail) = (Vec::with_capacity(code.len()), Vec::new());
    let mut to = vec![0; code.len() + 1];
    let mut k = 0;
    let mut moved: Vec<(usize, usize)> = Vec::new();
    let mut following = ends.iter().peekable();
    while k < code.len() {
        if let Some(&&(from, end)) = following.peek().filter(|e| e.0 == k) {
            following.next();
            if !(code[from - 1].leaves() || matches!(code[from - 1].op, Op::Goto | Op::Ret)) {
                labels.insert(fresh, from);
                out.push(jump(Op::Goto, fresh));
                fresh += 1;
            }
            moved.push((from, tail.len()));
            tail.extend_from_slice(&code[from..end]);
            k = end;
            continue;
        }
        to[k] = out.len();
        out.push(code[k].clone());
        k += 1;
    }
    for (from, at) in moved {
        to[from] = out.len() + at;
    }
    to[code.len()] = out.len() + tail.len();
    out.extend(tail);
    labels.values_mut().for_each(|l| *l = to[*l]);
    *code = out;
    compact(code, labels);
}

/// Copy the ends of the function to where something jumps to them.
fn copy_exits(code: &mut Vec<Insn>, labels: &mut Labels, script: bool) {
    let mut fresh = labels.keys().max().map_or(0, |l| l + 1);
    let mut out = Vec::with_capacity(code.len());
    let mut to = Vec::with_capacity(code.len() + 1);
    let mut added = Vec::new();
    for (k, i) in code.iter().enumerate() {
        to.push(out.len());
        let end = i.target.and_then(|t| labels.get(&t)).filter(|at| **at < code.len() && **at != k + 1);
        let end = end.and_then(|at| exit_at(code, *at));
        let end = end.filter(|end| !(script && end.last().is_some_and(returns)));
        let other = match i.op {
            Op::IfTrue => Op::IfFalse,
            Op::IfFalse => Op::IfTrue,
            Op::Goto => Op::Goto,
            _ => Op::Nop,
        };
        match end {
            Some(end) if other == Op::Goto => out.extend_from_slice(end),
            Some(end) if other != Op::Nop => {
                out.push(jump(other, fresh));
                out.extend_from_slice(end);
                added.push((fresh, out.len()));
                fresh += 1;
            }
            _ => out.push(i.clone()),
        }
    }
    to.push(out.len());
    labels.values_mut().for_each(|l| *l = to[*l]);
    labels.extend(added);
    *code = out;
    compact(code, labels);
}

/// Variables of one function whose statements are put in order by [`undo`].
const ROUNDS: usize = 32;

/// Undo the scrambled orders [`undo`] knows.  Was there one?
fn in_order(code: &mut Vec<Insn>, labels: &mut Labels, captured: &[u16], constants: &Constants) -> bool {
    let limit = 8 * code.len() + 4096;
    // (one round can show what the next one needs)
    for round in 0..ROUNDS {
        let Some(new) = undo(code, labels, captured, constants, limit, &[]) else { return round > 0 };
        (_, *code, *labels) = new;
    }
    true
}

/// Compute what does not depend on the input: obfuscators hide constants in
/// sums and add conditions that are always true or always false.  Then leave
/// out what cannot be reached any more.
fn simplify(code: &mut Vec<Insn>, labels: &mut Labels, captured: &[u16], constants: &Constants) -> bool {
    compute(code, labels);
    let limit = 8 * code.len() + 4096;
    let mut ordered = in_order(code, labels, captured, constants);
    for _ in 0..4 {
        let Some(new) = unflatten(code, labels, captured, None, limit) else { break };
        (*code, *labels) = new;
        compute(code, labels);
        ordered = true;
    }
    if code.len() < MANY {
        split_optional(code, labels);
        close_handlers(code, labels);
        unread_numbers(code, labels, captured);
        early_drops(code, labels);
    }
    ordered
}

/// Leave out the large numbers put in variables that nothing reads: those of
/// the statements that a variable put in order.
fn unread_numbers(code: &mut Vec<Insn>, labels: &mut Labels, captured: &[u16]) {
    let targets: HashSet<usize> = labels.values().copied().collect();
    let mut stores: HashMap<i32, Vec<usize>> = HashMap::new();
    let mut read: HashSet<i32> = captured.iter().map(|v| i32::from(*v)).collect();
    for (k, i) in code.iter().enumerate() {
        if matches!(i.op, Op::PutLoc | Op::SetLoc) && large_number(code, k, &targets).is_some() {
            stores.entry(i.arg).or_default().push(k);
        } else if op_name(i).contains("loc") {
            read.insert(i.arg);
        }
    }
    let mut gone = vec![false; code.len()];
    for k in stores.into_iter().filter(|s| !read.contains(&s.0)).flat_map(|s| s.1) {
        gone[k] = true;
        gone[k - 1] = code[k].op == Op::PutLoc;
    }
    remove(code, labels, &gone);
    compact(code, labels);
}

pub fn remove(code: &mut Vec<Insn>, labels: &mut Labels, gone: &[bool]) {
    let mut to = Vec::with_capacity(code.len() + 1);
    let mut kept = 0;
    for gone in gone {
        to.push(kept);
        kept += usize::from(!gone);
    }
    to.push(kept);
    let mut gone = gone.iter();
    code.retain(|_| gone.next() != Some(&true));
    labels.values_mut().for_each(|l| *l = to[*l]);
}

/// Where several ways meet to remove a value, remove it on each of them, and
/// with it the reading of a variable that was read just before.
fn early_drops(code: &mut Vec<Insn>, labels: &mut Labels) {
    let mut sources: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (k, i) in code.iter().enumerate() {
        if let Some(at) = i.target.and_then(|t| labels.get(&t)) {
            sources.entry(*at).or_default().push(k);
        }
    }
    let starts: HashSet<usize> = sources.keys().copied().collect();
    let (mut added, mut gone) = (Vec::new(), vec![false; code.len()]);
    for (at, from) in sources {
        if at > 0
            && code.get(at).is_some_and(|i| i.op == Op::Drop)
            && from.iter().all(|k| code[*k].op == Op::Goto && *k > 0 && repeats(code, *k - 1, &starts))
            && repeats(code, at - 1, &starts)
        {
            gone[at] = true;
            for k in from.into_iter().chain([at]) {
                gone[k - 1] = true;
            }
        }
    }
    for k in 1..code.len() {
        if code[k].op == Op::Drop && !gone[k - 1] && !gone[k] && !starts.contains(&k) && repeats(code, k - 1, &starts) {
            added.push(k);
        }
    }
    for k in added {
        (gone[k - 1], gone[k]) = (true, true);
    }
    remove(code, labels, &gone);
    compute(code, labels);
}

/// Does instruction `k` read a variable that is known to have a value?
/// `starts` has the instructions that something jumps to.
fn repeats(code: &[Insn], k: usize, starts: &HashSet<usize>) -> bool {
    let local = match code[k].op {
        Op::GetLoc | Op::GetArg | Op::GetVarRef => return true,
        Op::GetLocCheck => true,
        Op::GetVarRefCheck => false,
        _ => return false,
    };
    for at in (k.saturating_sub(64)..=k).rev() {
        if at < k {
            let i = &code[at];
            let same = match i.op {
                Op::GetLocCheck | Op::PutLoc | Op::PutLocCheck | Op::PutLocCheckInit => local,
                Op::GetVarRefCheck | Op::PutVarRefCheck | Op::PutVarRefCheckInit => !local,
                Op::SetLocUninitialized if local && i.arg == code[k].arg => return false,
                _ => false,
            };
            if same && i.arg == code[k].arg {
                return true;
            }
        }
        if starts.contains(&at) {
            return false;
        }
    }
    false
}

/// Where the function ends: a script does at its last instruction only, and so
/// does a function whose last statement is a `try`.
fn place_ends(code: &mut Vec<Insn>, labels: &mut Labels, script: bool) {
    let fresh = labels.keys().max().map_or(0, |l| l + 1);
    let after_call = |k: usize| k >= 2 && code[k - 1].op == Op::Drop && code[k - 2].op == Op::Gosub;
    let last = |k: usize| matches!(code.get(k + 1..k + 3), Some([a, b]) if a.op == Op::Gosub && b.op == Op::Throw);
    // (a module starts with its functions, in a part of its own)
    let start = match &code[..] {
        [this, skip, ..] if (this.op, skip.op) == (Op::PushThis, Op::IfFalse) => {
            skip.target.and_then(|t| labels.get(&t)).copied()
        }
        _ => None,
    };
    let ends = |k: usize| code[k].op == Op::ReturnUndef && start != Some(k + 1);
    let tries = (0..code.len()).any(|k| ends(k) && after_call(k) && last(k));
    let moved: Vec<usize> =
        (0..code.len().saturating_sub(1)).filter(|k| ends(*k) && (script || tries && after_call(*k))).collect();
    if !moved.is_empty() {
        if code.last().is_some_and(|i| i.op != Op::ReturnUndef) {
            code.push(ins(Op::ReturnUndef, 0));
        }
        labels.insert(fresh, code.len() - 1);
        moved.into_iter().for_each(|k| code[k] = jump(Op::Goto, fresh));
    }
    gather_exits(code, labels);
    after_finally(code, labels);
}

/// A jump out of `try` blocks and loops takes them off the stack, and calls
/// `finally`, on its way: put that where the jump is.
fn gather_exits(code: &mut Vec<Insn>, labels: &mut Labels) {
    let mut uses = uses_of(code, labels);
    let mut k = 0;
    while k < code.len() {
        k += 1;
        let at = code[k - 1].target.filter(|_| code[k - 1].op == Op::Goto).and_then(|t| labels.get(&t)).copied();
        // (what follows `finally` is in its place)
        let apart =
            |at: &usize| *at > k && uses.get(at) == Some(&1) && (code[at - 1].op == Op::Goto || code[at - 1].leaves());
        let Some(at) = at.filter(apart) else { continue };
        let cleans = |i: &&Insn| matches!(i.op, Op::Drop | Op::Undefined | Op::Gosub | Op::IteratorClose);
        let count = code[at..].iter().take_while(cleans).count();
        let inside = (at + 1..=at + count).any(|n| uses.contains_key(&n));
        if count == 0 || inside || !code.get(at + count).is_some_and(|i| i.op == Op::Goto) {
            continue;
        }
        // `goto` is replaced, and the instructions between move behind it
        let block: Vec<Insn> = code.drain(at..=at + count).collect();
        code.splice(k - 1..k, block);
        for l in labels.values_mut() {
            *l = match *l {
                l if l == at => k - 1,
                l if l > at => l - 1,
                l if l >= k => l + count,
                l => l,
            };
        }
        k -= 1;
        uses = uses_of(code, labels);
    }
}

/// The blocks of `try` and `catch` end after `finally`, where a compiler has
/// the next statement.  Where that one is elsewhere, a jump leads to it.
fn after_finally(code: &mut Vec<Insn>, labels: &mut Labels) {
    let mut fresh = labels.keys().max().map_or(0, |l| l + 1);
    for k in (1..code.len().saturating_sub(1)).rev() {
        // the last end of the block, and the handler that calls `finally`
        let [end, call, throw] = &code[k - 1..k + 2] else { continue };
        if (end.op, call.op, throw.op) != (Op::Goto, Op::Gosub, Op::Throw) {
            continue;
        }
        let place = |i: &Insn| i.target.and_then(|t| labels.get(&t)).copied();
        let (Some(to), Some(block)) = (place(end), place(call).filter(|b| *b > k)) else { continue };
        // (a `finally` in it has an end of its own)
        let mut inner = 0;
        let ret = (block..code.len()).find(|n| {
            inner += i32::from(code[*n].op == Op::Gosub && code.get(n + 1).is_some_and(|i| i.op == Op::Throw));
            inner -= i32::from(code[*n].op == Op::Ret);
            inner < 0
        });
        let Some(after) = ret.map(|r| r + 1).filter(|a| *a != to) else { continue };
        let ends: Vec<usize> = (2..code.len())
            .filter(|n| code[*n].op == Op::Goto && place(&code[*n]) == Some(to))
            .filter(|n| code[n - 1].op == Op::Drop && code[n - 2].op == Op::Gosub && place(&code[n - 2]) == Some(block))
            .collect();
        if !ends.contains(&(k - 1)) {
            continue;
        }
        let onward = end.clone();
        labels.values_mut().filter(|l| **l >= after).for_each(|l| *l += 1);
        labels.insert(fresh, after);
        ends.into_iter().for_each(|n| code[n].target = Some(fresh));
        code.insert(after, onward);
        // (those before `after` have not moved, and the others are done)
        fresh += 1;
    }
}

/// After an empty `catch` clause, that of QuickJS has the handler for what
/// the clause throws; others have it at the end of the loop around.
fn close_handlers(code: &mut Vec<Insn>, labels: &mut Labels) {
    let mut fresh = labels.keys().max().map_or(0, |l| l + 1);
    for k in (0..code.len().saturating_sub(2)).rev() {
        let throws = |i: &Insn| {
            let at = i.target.and_then(|t| labels.get(&t)).copied()?;
            Some(at != k + 3 && op_name(code.get(at)?) == "throw")
        };
        let [catch, drop, after] = &code[k..k + 3] else { continue };
        if (op_name(catch), op_name(drop)) != ("catch", "drop")
            || op_name(after) == "goto"
            || throws(catch) != Some(true)
        {
            continue;
        }
        labels.values_mut().filter(|l| **l >= k + 2).for_each(|l| *l += 2);
        labels.insert(fresh, k + 3);
        labels.insert(fresh + 1, k + 4);
        code[k].target = Some(fresh);
        code.splice(k + 2..k + 2, [jump(Op::Goto, fresh + 1), ins(Op::Throw, 0)]);
        fresh += 2;
    }
    compute(code, labels);
}

/// Instructions in more than any real function: beyond, some work whose time
/// grows with the square of their number is not done.
pub const MANY: usize = 100_000;

/// Some compilers have one place that gives `undefined` for all of
/// `a?.b?.c`; that of QuickJS has one for each `?.`.
fn split_optional(code: &mut Vec<Insn>, labels: &mut Labels) {
    let mut fresh = labels.keys().max().map_or(0, |l| l + 1);
    let mut k = 1;
    while k < code.len() {
        k += 1;
        let i = &code[k - 1];
        let Some(at) = i.target.and_then(|t| labels.get(&t)).copied() else { continue };
        if op_name(i) != "if_true" || op_name(&code[k - 2]) != "is_undefined_or_null" || at <= k {
            continue;
        }
        let Some([drop, undefined, after]) = code.get(at..at + 3) else { continue };
        if (op_name(drop), op_name(undefined)) != ("drop", "undefined") {
            continue;
        }
        let end = if op_name(after) == "goto" {
            after.target
        } else {
            labels.insert(fresh, at + 2);
            fresh += 1;
            Some(fresh - 1)
        };
        let Some(end) = end else { continue };
        let copy = [drop.clone(), undefined.clone(), jump(Op::Goto, end)];
        code[k - 1] = jump(Op::IfFalse, fresh);
        labels.values_mut().filter(|l| **l >= k).for_each(|l| *l += 3);
        labels.insert(fresh, k + 3);
        fresh += 1;
        code.splice(k..k, copy);
    }
    compute(code, labels);
}

pub fn compute(code: &mut Vec<Insn>, labels: &mut Labels) {
    let used: HashSet<u32> = code.iter().filter_map(|i| i.target).collect();
    labels.retain(|l, _| used.contains(l));
    let targets: HashSet<usize> = labels.values().copied().collect();
    let mut out: Vec<Insn> = Vec::with_capacity(code.len());
    // where each instruction goes
    let mut to = Vec::with_capacity(code.len() + 1);
    // (nothing before this one may change: something jumps there)
    let mut fixed = 0;
    for (k, i) in code.drain(..).enumerate() {
        if targets.contains(&k) {
            fixed = out.len();
        }
        to.push(out.len());
        out.push(i);
        while let Some((n, new)) = shorter(&out[fixed..]) {
            out.truncate(out.len() - n);
            out.extend(new);
        }
    }
    to.push(out.len());
    for at in labels.values_mut() {
        *at = to[*at];
    }
    *code = out;
    compact(code, labels);
}

/// Which instructions can be reached.
fn reached(code: &[Insn], labels: &Labels) -> Vec<bool> {
    let mut reached = vec![false; code.len()];
    let mut todo = vec![0];
    while let Some(mut k) = todo.pop() {
        while k < code.len() && !std::mem::replace(&mut reached[k], true) {
            todo.extend(code[k].target.and_then(|t| labels.get(&t)));
            if op_name(&code[k]) == "goto" || leaves(op_name(&code[k])) {
                break;
            }
            k += 1;
        }
    }
    reached
}

/// Leave out what cannot be reached, and jumps to what follows.
fn compact(code: &mut Vec<Insn>, labels: &mut Labels) {
    let out = std::mem::take(code);
    // what is reached, without jumps to what follows
    let reached = reached(&out, labels);
    let mut to = Vec::with_capacity(out.len() + 1);
    for (k, i) in out.into_iter().enumerate() {
        to.push(code.len());
        let follows = |t: u32| labels.get(&t).is_some_and(|&t| t > k && !reached[k + 1..t].contains(&true));
        if reached[k] && !(op_name(&i) == "goto" && i.target.is_some_and(follows)) {
            code.push(i);
        }
    }
    to.push(code.len());
    for at in labels.values_mut() {
        *at = to[*at];
    }
}

/// Does an instruction end the function?
fn leaves(name: &str) -> bool {
    ["return", "throw", "tail_call", "ret"].iter().any(|n| name.starts_with(n))
}

/// What is known of a value the code computes with.
#[derive(Clone, PartialEq)]
enum Known {
    Int(i64),
    Bool(bool),
    Undefined,
    /// Not a number those variables hold, but true or false in a condition.
    Like(bool),
    /// A variable, by the instruction that reads it.
    Variable(Op, i32),
}

impl Known {
    fn truth(&self) -> Option<bool> {
        match self {
            Known::Int(v) => Some(*v != 0),
            Known::Bool(b) | Known::Like(b) => Some(*b),
            Known::Undefined => Some(false),
            Known::Variable(..) => None,
        }
    }
}

pub fn op_name(i: &Insn) -> &'static str {
    i.op.info().name
}

/// The value that the end of `code` computes, and where that starts.
fn value(code: &[Insn], depth: usize) -> Option<(usize, Known)> {
    let (last, before) = code.split_last()?;
    if depth > 8 {
        return None;
    }
    let one = || value(before, depth + 1);
    let new = match op_name(last) {
        "push_i32" => Known::Int(last.arg.into()),
        "push_true" => Known::Bool(true),
        "push_false" => Known::Bool(false),
        "undefined" => Known::Undefined,
        "get_loc" | "get_arg" | "get_var_ref" | "get_loc_check" | "get_var_ref_check" => {
            Known::Variable(last.op, last.arg)
        }
        "dup" => one()?.1,
        // `![]`
        "array_from" if last.arg == 0 => Known::Like(true),
        // (never empty)
        "typeof" => return one().map(|(at, _)| (at, Known::Like(true))),
        "lnot" => {
            let (at, v) = one()?;
            return Some((at, Known::Bool(!v.truth()?)));
        }
        "is_undefined" | "is_undefined_or_null" => {
            let (at, v) = one()?;
            return match v {
                Known::Variable(..) => None,
                v => Some((at, Known::Bool(v == Known::Undefined))),
            };
        }
        op @ ("neg" | "not") => {
            return match one()? {
                (at, Known::Int(v)) if op == "neg" && v != 0 => Some((at, Known::Int(-v))),
                (at, Known::Int(v)) if op == "not" => Some((at, Known::Int(i64::from(!(v as i32))))),
                _ => None,
            }
        }
        op if BINARY.contains(&op) => {
            if let Some((_, rest)) = before.split_last().filter(|(d, _)| op_name(d) == "dup") {
                let (at, v) = value(rest, depth + 1)?;
                return Some((at, binary(op, &v, &v)?));
            }
            let (middle, b) = one()?;
            let (at, a) = value(&code[..middle], depth + 1)?;
            return Some((at, binary(op, &a, &b)?));
        }
        _ => return None,
    };
    Some((code.len() - 1, new))
}

fn binary(op: &str, a: &Known, b: &Known) -> Option<Known> {
    let (p, q) = match (a, b) {
        (Known::Int(p), Known::Int(q)) => (*p, *q),
        // (0, or not a number)
        (Known::Variable(..), _) if a == b => {
            return match op {
                "xor" => Some(Known::Int(0)),
                "sub" => Some(Known::Like(false)),
                "lt" | "gt" => Some(Known::Bool(false)),
                _ => None,
            }
        }
        (Known::Undefined, Known::Undefined) if op == "strict_eq" => return Some(Known::Bool(true)),
        _ => return None,
    };
    // (the conversions of the bitwise operators)
    let (x, y) = (p as i32, q as i32);
    let int = match op {
        "add" => p + q,
        "sub" => p - q,
        // (not -0)
        "mul" if p != 0 && q != 0 || p >= 0 && q >= 0 => p.checked_mul(q)?,
        "mod" if p >= 0 && q > 0 => p % q,
        "div" if p > 0 && q > 0 && p % q == 0 => p / q,
        "and" => (x & y).into(),
        "or" => (x | y).into(),
        "xor" => (x ^ y).into(),
        "shl" => x.wrapping_shl(y as u32).into(),
        "sar" => x.wrapping_shr(y as u32).into(),
        "shr" => (x as u32).wrapping_shr(y as u32).into(),
        _ => {
            return Some(Known::Bool(match op {
                "lt" => p < q,
                "lte" => p <= q,
                "gt" => p > q,
                "gte" => p >= q,
                "eq" | "strict_eq" => p == q,
                "neq" | "strict_neq" => p != q,
                _ => return None,
            }))
        }
    };
    // (what a number holds exactly)
    (int.abs() < 1 << 53).then_some(Known::Int(int))
}

/// What the last instructions of `code` can be replaced with: how many, and
/// by what.
fn shorter(code: &[Insn]) -> Option<(usize, Option<Insn>)> {
    let (last, before) = code.split_last()?;
    match op_name(last) {
        op @ ("if_false" | "if_true") => {
            let (at, v) = value(before, 0)?;
            let goes = v.truth()? == (op == "if_true");
            Some((code.len() - at, if goes { Some(jump(Op::Goto, last.target?)) } else { None }))
        }
        "drop" => match value(before, 0)? {
            (_, Known::Variable(op, _)) if op.info().name.ends_with("check") => None,
            (at, _) => Some((code.len() - at, None)),
        },
        _ => {
            let (at, v) = value(code, 0)?;
            let new = match v {
                Known::Int(v) => ins(Op::PushI32, i32::try_from(v).ok()?),
                Known::Bool(v) => ins(if v { Op::PushTrue } else { Op::PushFalse }, 0),
                _ => return None,
            };
            (at + 1 < code.len()).then_some((code.len() - at, Some(new)))
        }
    }
}

// ---------------------------------------------------------- flattening --

/// The number that instruction `k` takes, if it can be that of a statement.
fn large_number(code: &[Insn], k: usize, is_target: &HashSet<usize>) -> Option<i32> {
    let before = &code[k.checked_sub(1)?];
    (before.op == Op::PushI32 && !is_target.contains(&k) && before.arg.unsigned_abs() >= 1000).then_some(before.arg)
}

/// An obfuscator hides the order of the statements of some functions: a variable
/// holds the number of the next one, for a list of conditions to find.
/// Follow the values of such variables, and put the code found in the order a
/// compiler would.  `None` if there is nothing of the kind.  `only`: follow
/// that variable, and no other.
pub fn unflatten(
    code: &[Insn],
    labels: &Labels,
    captured: &[u16],
    only: Option<u16>,
    limit: usize,
) -> Option<(Vec<Insn>, Labels)> {
    let target = |i: &Insn| i.target.and_then(|t| labels.get(&t)).copied();
    let is_target: HashSet<usize> = code.iter().filter_map(target).collect();
    let number = |k: usize| large_number(code, k, &is_target);
    // the variables that get such numbers, unless they are used in ways that
    // those of an obfuscator are not
    let mut state: BTreeMap<u16, (bool, bool)> = BTreeMap::new();
    for (k, i) in code.iter().enumerate() {
        let name = op_name(i);
        if !name.contains("loc") || name.contains("var_ref") {
            continue;
        }
        let v = i.arg as u16;
        let s = state.entry(v).or_insert((false, !captured.contains(&v)));
        match name {
            "get_loc" => {}
            "put_loc" | "set_loc" => s.0 |= number(k).is_some(),
            "inc_loc" if i.arg2 == STEP => {}
            _ => s.1 = false,
        }
    }
    let mut state: Vec<u16> = state
        .into_iter()
        .filter(|s| s.1 == (true, true) && only.map_or(true, |v| v == s.0))
        .map(|s| s.0)
        .take(63)
        .collect();
    // The function may start with a condition on a variable that has no value
    // yet: it comes last.
    let (mut k, mut before) = (0, Vec::new());
    let unset = loop {
        let Some(i) = code.get(k) else { break None };
        let v = Some(i.arg as u16);
        match op_name(i) {
            "push_this" | "undefined" | "push_i32" | "special_object" | "get_arg" => {}
            "put_loc" | "set_loc_uninitialized" => before.push(v?),
            "get_loc" if !before.contains(&v?) => break v.filter(|v| !state.contains(v)),
            "goto" if before.len() <= code.len() => {
                before.push(u16::MAX);
                k = target(i)?;
                continue;
            }
            _ => break None,
        }
        k += 1;
    };
    let tested =
        |k: usize| ["if_true", "if_false", "lnot"].iter().any(|n| code.get(k + 1).is_some_and(|i| op_name(i) == *n));
    let unset = unset.filter(|_| only.is_none() && tested(k));
    let numbers_end = state.len();
    state.extend(unset);
    let state_of = |i: &Insn, name: &str| {
        (op_name(i) == name).then_some(i.arg as u16).and_then(|v| state.iter().position(|s| *s == v))
    };
    if !code.iter().any(|i| state_of(i, "get_loc").is_some()) {
        return None;
    }
    reorder(code, labels, &state[..numbers_end], unset, limit)
}

/// Instructions that are done one after the other.
#[derive(Default)]
struct Part {
    /// Where it is in the original code: the first instruction, and the
    /// number of a piece of it.
    from: (usize, usize),
    code: Vec<Insn>,
    /// The last instruction, when it can jump, and where to.
    branch: Option<(Insn, usize)>,
    next: Option<usize>,
}

/// Where `n` leads, past the parts that are empty.
fn skip_empty(parts: &[Part], mut n: usize) -> usize {
    for _ in 0..parts.len() {
        match &parts[n] {
            Part { code, branch: None, next: Some(next), .. } if code.is_empty() => n = *next,
            _ => break,
        }
    }
    n
}

/// Follow the code from its start, with a copy for each of the values that
/// the variables of `state` have there, and put it in the order a compiler
/// would.  `unset` is a variable without a value at the start.
fn reorder(
    code: &[Insn],
    labels: &Labels,
    state: &[u16],
    unset: Option<u16>,
    limit: usize,
) -> Option<(Vec<Insn>, Labels)> {
    let target = |i: &Insn| i.target.and_then(|t| labels.get(&t)).copied();
    let is_target: HashSet<usize> = code.iter().filter_map(target).collect();
    let numbers_end = state.len();
    let state: Vec<u16> = state.iter().copied().chain(unset).collect();
    let state_of = |i: &Insn, name: &str| {
        (op_name(i) == name).then_some(i.arg as u16).and_then(|v| state.iter().position(|s| *s == v))
    };
    let number = |k: usize| large_number(code, k, &is_target);
    // where their values matter
    let mut live = vec![0u64; code.len() + 1];
    loop {
        let mut changed = false;
        for (k, i) in code.iter().enumerate().rev() {
            let name = op_name(i);
            let mut l = target(i).map_or(0, |t| live[t]);
            if name != "goto" && !leaves(name) {
                l |= live[k + 1];
            }
            if let Some(s) = state_of(i, "put_loc").or_else(|| state_of(i, "set_loc")) {
                l &= !(1 << s);
            }
            if let Some(s) = state_of(i, "get_loc").or_else(|| state_of(i, "inc_loc")) {
                l |= 1 << s;
            }
            changed |= std::mem::replace(&mut live[k], l) != l;
        }
        if !changed {
            break;
        }
    }

    // copies of the code for the values the variables have there
    // (none: `undefined`)
    type Values = BTreeMap<usize, Option<i32>>;
    let mut numbers: HashMap<(usize, Values), usize> = HashMap::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut todo: Vec<(usize, usize, Values)> = Vec::new();
    let mut part_at = |at: usize, values: &Values, parts: &mut Vec<Part>, todo: &mut Vec<(usize, usize, Values)>| {
        let values: Values = values.iter().filter(|(s, _)| live[at] >> **s & 1 != 0).map(|(s, v)| (*s, *v)).collect();
        *numbers.entry((at, values.clone())).or_insert_with(|| {
            parts.push(Part::default());
            todo.push((parts.len() - 1, at, values));
            parts.len() - 1
        })
    };
    let start = unset.map(|_| (numbers_end, None)).into_iter().collect();
    part_at(0, &start, &mut parts, &mut todo);
    let mut size = 0;
    while let Some((n, start, mut values)) = todo.pop() {
        let mut part = Part { from: (start, 0), ..Part::default() };
        let mut k = start;
        while let Some(i) = code.get(k) {
            size += 1;
            if size > limit {
                return None;
            }
            if k != start && is_target.contains(&k) {
                break;
            }
            k += 1;
            if i.op == Op::IncLoc && i.arg2 == STEP {
                let v = values.get_mut(&state_of(i, "inc_loc")?)?.as_mut()?;
                *v = v.checked_add(1)?;
                continue;
            }
            match state_of(i, "get_loc").and_then(|s| values.get(&s)) {
                Some(Some(v)) => part.code.push(ins(Op::PushI32, *v)),
                Some(None) => part.code.push(ins(Op::Undefined, 0)),
                None => part.code.push(i.clone()),
            }
            if let Some(s) = state_of(i, "put_loc").or_else(|| state_of(i, "set_loc")) {
                match number(k - 1) {
                    Some(v) if s < numbers_end => values.insert(s, Some(v)),
                    _ => values.remove(&s),
                };
            }
            // (closures may use that one)
            if op_name(i).starts_with("fclosure") || op_name(i) == "set_loc_uninitialized" {
                values.remove(&numbers_end);
            }
            let mut goes_on = true;
            while let Some((n, new)) = shorter(&part.code) {
                part.code.truncate(part.code.len() - n);
                part.code.extend(new);
            }
            let last = part.code.last();
            // (a condition that is gone does not jump)
            if let (Some(last), true) = (last.cloned(), i.target.is_some()) {
                if let Some(to) = target(&last) {
                    part.code.pop();
                    if op_name(&last) == "goto" {
                        k = to;
                        break;
                    }
                    // (what is changed before a handler, or in `finally`, can have
                    // any value then)
                    let mut known = if last.op == Op::Gosub { Values::new() } else { values.clone() };
                    if matches!(last.op, Op::Catch | Op::Gosub) {
                        let from = if last.op == Op::Catch { k } else { to };
                        let changed = changed_inside(code, labels, from, &state, numbers_end);
                        let kept = if last.op == Op::Catch { &mut known } else { &mut values };
                        kept.retain(|s, _| changed >> *s & 1 == 0);
                    }
                    let to = if last.op == Op::Catch {
                        // (each `try` has a handler of its own)
                        parts.push(Part::default());
                        todo.push((parts.len() - 1, to, known));
                        parts.len() - 1
                    } else {
                        part_at(to, &known, &mut parts, &mut todo)
                    };
                    part.branch = Some((last, to));
                    break;
                }
            }
            if i.target.is_none() && leaves(op_name(i)) {
                goes_on = false;
            }
            if !goes_on {
                k = usize::MAX;
                break;
            }
        }
        if k != usize::MAX {
            if k >= code.len() {
                return None;
            }
            part.next = Some(part_at(k, &values, &mut parts, &mut todo));
        }
        parts[n] = part;
    }

    // what follows a `try` block is not part of it
    for n in 0..parts.len() {
        if parts[n].branch.as_ref().is_some_and(|b| b.0.op == Op::Catch) && parts.len() < MANY {
            let Some(body) = parts[n].next else { continue };
            let edges = |m: usize| [parts[m].branch.as_ref().map(|b| b.1), parts[m].next];
            let part = |m: usize| (&parts[m].code[..], parts[m].branch.as_ref().map(|b| &b.0));
            for (m, end) in protected(n, body, &part, &edges).1 {
                let rest = parts[m].code.split_off(end);
                if rest.is_empty() || parts[m].branch.is_none() && parts[m].next.is_none() {
                    parts[m].code.extend(rest);
                    continue;
                }
                let from = (parts[m].from.0, parts[m].from.1 + end);
                let after = Part { from, code: rest, branch: parts[m].branch.take(), next: parts[m].next };
                parts.push(after);
                parts[m].next = Some(parts.len() - 1);
            }
        }
    }

    // so is what a loop leaves on the stack, on the way out of it
    let mut entries = vec![0; parts.len()];
    for part in &parts {
        for m in part.branch.iter().map(|b| b.1).chain(part.next) {
            entries[m] += 1;
        }
    }
    let mut leaving = vec![false; parts.len()];
    for n in 0..entries.len() {
        let cleans = |i: &Insn| matches!(i.op, Op::Drop | Op::IteratorClose);
        let count = parts[n].code.iter().take_while(|i| cleans(i)).count();
        if entries[n] != 1 || parts.len() >= MANY {
            continue;
        }
        if count == 0 {
            // `return` out of a loop: takes away what was there before
            let mut height = 0;
            let below = parts[n].code.iter().any(|i| {
                let (pop, push) = stack_effect(i);
                let below = height < pop;
                height += push - pop;
                below
            });
            let ends = |m: usize| {
                let part = &parts[m];
                part.branch.is_none() && part.code.len() <= SHORT && part.code.last().is_some_and(|i| i.leaves())
            };
            let part = &parts[n];
            let finally = part.branch.as_ref().is_some_and(|b| b.0.op == Op::Gosub) && part.next.is_some_and(ends);
            leaving[n] = below && (ends(n) || finally);
            continue;
        }
        leaving[n] = true;
        let part = &mut parts[n];
        if part.code.len() > count && !(part.next.is_none() && part.branch.is_none() && part.code.len() <= SHORT) {
            let rest = part.code.split_off(count);
            let from = (part.from.0, part.from.1 + count);
            let after = Part { from, code: rest, branch: part.branch.take(), next: part.next };
            parts.push(after);
            leaving.push(false);
            let last = parts.len() - 1;
            parts[n].next = Some(last);
        }
    }
    leaving.resize(parts.len(), false);

    // leave out the parts that are empty
    let contents: Vec<_> = parts.iter().map(|p| (&p.code[..], p.branch.as_ref().map(|b| &b.0))).collect();
    let same = alike(&contents, &|n| parts[n].from, &|n| {
        [parts[n].branch.as_ref().map(|b| skip_empty(&parts, b.1)), parts[n].next.map(|n| skip_empty(&parts, n))]
    });
    let skip = |n: usize| same[skip_empty(&parts, n)];
    // (the same handler in two places stays one for each)
    let mut handlers: HashMap<usize, usize> = HashMap::new();
    let mut taken = HashSet::new();
    for own in [false, true] {
        for (n, part) in parts.iter().enumerate().filter(|(n, _)| same[*n] == *n) {
            if let Some((_, to)) = part.branch.as_ref().filter(|b| b.0.op == Op::Catch) {
                let to = if own { skip_empty(&parts, *to) } else { skip(*to) };
                if !handlers.contains_key(&n) && taken.insert(to) {
                    handlers.insert(n, to);
                }
            }
        }
    }
    let jumps_to = |n: usize| {
        let to = parts[n].branch.as_ref()?.1;
        Some(handlers.get(&n).copied().unwrap_or_else(|| skip(to)))
    };
    let next = |n: usize| [jumps_to(n), parts[n].next.map(skip)];
    let mut order = Vec::new();
    // (what gets the next value of an iterator is at the end of its loop)
    let iterates = |n: usize| {
        parts[n].branch.is_some()
            && parts[n].code.iter().any(|i| ["for_in_next", "for_of_next", "for_await_of_next"].contains(&op_name(i)))
    };
    // (the only part that leads to one that leaves a loop)
    let mut before = vec![None; parts.len()];
    for n in (0..parts.len()).filter(|n| same[*n] == *n && !iterates(*n)) {
        for m in next(n).into_iter().flatten().filter(|m| leaving[*m]) {
            before[m] = Some(n);
        }
    }
    let graph = Graph { next: &next, iterates: &iterates, before: &before };
    arrange(&(0..parts.len()).collect::<Vec<_>>(), &[skip(0)], None, &graph, 0, &mut order);
    let handlers = parts.iter().filter(|p| p.branch.as_ref().is_some_and(|b| op_name(&b.0) == "catch")).count();
    let worth = handlers.saturating_mul(parts.len()) < 100 * MANY;
    for n in (0..parts.len()).filter(|_| worth) {
        if parts[n].branch.as_ref().is_some_and(|b| op_name(&b.0) == "catch") && skip(n) == n {
            place_handler(n, &contents, &next, &mut order);
        }
    }
    if worth {
        place_finally(&contents, &next, &mut order);
    }
    let (mut out, mut at) = (Vec::new(), HashMap::new());
    // (a loop that starts the function may have its test last)
    if order.first() != Some(&skip(0)) {
        out.push(jump(Op::Goto, skip(0) as u32));
    }
    for (k, &n) in order.iter().enumerate() {
        at.insert(n as u32, out.len());
        out.extend(parts[n].code.iter().cloned());
        let following = order.get(k + 1).copied();
        let mut next = parts[n].next.map(skip);
        if let Some((last, to)) = &parts[n].branch {
            let (mut last, mut to) = (last.clone(), jumps_to(n).unwrap_or(*to));
            let other = match op_name(&last) {
                "if_true" => Some(Op::IfFalse),
                "if_false" => Some(Op::IfTrue),
                _ => None,
            };
            if let (Some(other), Some(after)) = (other, next) {
                if Some(to) == following && next != following {
                    last = jump(other, 0);
                    (to, next) = (after, Some(to));
                }
            }
            last.target = Some(to as u32);
            out.push(last);
        }
        if next.is_some() && next != following {
            out.push(jump(Op::Goto, next? as u32));
        }
    }
    // the variables themselves, if nothing reads them now
    let read: HashSet<usize> = out.iter().filter_map(|i| state_of(i, "get_loc")).collect();
    let unused = |i: &Insn, name: &str| state_of(i, name).is_some_and(|s| s < numbers_end && !read.contains(&s));
    let mut gone = vec![false; out.len()];
    let starts: HashSet<usize> = at.values().copied().collect();
    for k in 0..out.len() {
        if unused(&out[k], "put_loc") && k > 0 && op_name(&out[k - 1]) == "push_i32" && !starts.contains(&k) {
            (gone[k - 1], gone[k]) = (true, true);
        }
        gone[k] |= unused(&out[k], "set_loc");
    }
    let mut to = Vec::with_capacity(out.len() + 1);
    let mut kept = Vec::with_capacity(out.len());
    for (i, gone) in out.into_iter().zip(gone) {
        to.push(kept.len());
        if !gone {
            kept.push(i);
        }
    }
    to.push(kept.len());
    at.values_mut().for_each(|a| *a = to[*a]);
    Some((kept, at))
}

/// Which variables of `state` can change from instruction `from` until what is
/// on top of the stack there is taken off: in a `try` block, or in `finally`.
/// Closures may use those from `shared` on.
fn changed_inside(code: &[Insn], labels: &Labels, from: usize, state: &[u16], shared: usize) -> u64 {
    let (mut changed, mut seen, mut todo) = (0, HashMap::new(), vec![(from, 1)]);
    while let Some((k, height)) = todo.pop() {
        let Some(i) = code.get(k) else { return u64::MAX };
        match seen.insert(k, height) {
            Some(old) if old == height => continue,
            Some(_) => return u64::MAX,
            None => {}
        }
        let name = op_name(i);
        let closure = name.starts_with("fclosure");
        if closure || name.contains("loc") && !name.starts_with("get_") {
            let is = |s: usize, v: u16| if closure { s >= shared } else { i32::from(v) == i.arg };
            changed |= state.iter().enumerate().filter(|(s, v)| is(*s, **v)).fold(0, |all, (s, _)| all | 1 << s);
        }
        let (pop, push) = stack_effect(i);
        if height <= pop && i.op != Op::Dup || i.op == Op::NipCatch {
            continue;
        }
        let height = height - pop + push;
        if let Some(to) = i.target {
            let Some(to) = labels.get(&to) else { return u64::MAX };
            todo.push((*to, height + i32::from(i.op == Op::Gosub)));
        }
        if i.op != Op::Goto && !leaves(name) {
            todo.push((k + 1, height));
        }
    }
    changed
}

/// For each part of a program, the first one that does the same and comes from
/// the same place: copies made for values that turned out not to matter.
fn alike(parts: &[(&[Insn], Option<&Insn>)], from: &dyn Fn(usize) -> (usize, usize), next: Edges) -> Vec<usize> {
    let content = |i: &Insn| (i.op as usize, i.arg, i.atom, i.arg2);
    let mut first = HashMap::new();
    let mut class: Vec<usize> = parts
        .iter()
        .enumerate()
        .map(|(n, (code, branch))| {
            let does = (code.iter().map(content).collect::<Vec<_>>(), branch.map(content));
            *first.entry((from(n), does)).or_insert(n)
        })
        .collect();
    // tell apart those that go on differently, until there are no more
    let mut count = first.len();
    for _ in 0..1000 {
        let mut first = HashMap::new();
        let new = (0..parts.len())
            .map(|n| *first.entry((class[n], next(n).map(|m| m.map(|m| class[m])))).or_insert(n))
            .collect();
        class = new;
        if first.len() == count {
            return class;
        }
        count = first.len();
    }
    (0..parts.len()).collect()
}

type Edges<'a> = &'a dyn Fn(usize) -> [Option<usize>; 2];

/// How many values `i` takes from the stack and puts there.
fn stack_effect(i: &Insn) -> (i32, i32) {
    let info = i.op.info();
    let more = if matches!(info.fmt, Fmt::npop | Fmt::npop_u16) { i.arg } else { 0 };
    (i32::from(info.n_pop) + more, i32::from(info.n_push))
}

/// The parts of the `try` block that starts at part `body`, and where each of
/// those that end it does: until the place of the handler is taken off the
/// stack.  Part `n` has the `catch`.
fn protected<'a>(
    n: usize,
    body: usize,
    part: &dyn Fn(usize) -> (&'a [Insn], Option<&'a Insn>),
    next: Edges,
) -> (HashSet<usize>, Vec<(usize, usize)>) {
    let (mut inside, mut todo, mut ends) = (HashSet::from([body]), vec![(body, 0)], Vec::new());
    while let Some((m, mut height)) = todo.pop() {
        let (code, branch) = part(m);
        let end = code.iter().chain(branch).position(|i| {
            let (pop, push) = stack_effect(i);
            let below = height < pop;
            height += push - pop;
            below
        });
        match end {
            // (`finally` runs next, and what is left of it goes with it)
            Some(end) if branch.is_some_and(|b| b.op == Op::Gosub) && end + 2 >= code.len() => {
                let Some(back) = next(m)[1] else { continue };
                let (code, branch) = part(back);
                let short = branch.is_none() && code.len() <= 2 && code.last().is_some_and(|i| i.leaves());
                if short && inside.insert(back) {
                    ends.push((back, code.len()));
                } else if code.first().is_some_and(|i| i.op == Op::Drop) && inside.insert(back) {
                    ends.push((back, 1));
                }
            }
            Some(end) => {
                ends.push((m, (end + 1).min(code.len())));
                // (the call of `finally` can be a part of its own)
                let [None, Some(call)] = next(m) else { continue };
                let calls = matches!(part(call), ([i], Some(b)) if i.op == Op::Undefined && b.op == Op::Gosub);
                if end + 1 >= code.len() && calls && inside.insert(call) {
                    let back = next(call)[1].filter(|b| part(*b).0.first().is_some_and(|i| i.op == Op::Drop));
                    if let Some(back) = back.filter(|b| inside.insert(*b)) {
                        ends.push((back, 1));
                    }
                }
            }
            None => {
                for m in next(m).into_iter().flatten() {
                    if m != n && inside.insert(m) {
                        todo.push((m, height));
                    }
                }
            }
        }
    }
    (inside, ends)
}

/// Put what handles the exceptions of part `n`, which ends with `catch`, just
/// after the last part it protects.
fn place_handler(n: usize, code: &[(&[Insn], Option<&Insn>)], next: Edges, order: &mut Vec<usize>) {
    let [Some(handler), Some(body)] = next(n) else { return };
    // (what a loop around leads to again does not count)
    let reach = |from: usize, finally: bool| {
        let (mut seen, mut todo) = (HashSet::from([n, from]), vec![from]);
        while let Some(m) = todo.pop() {
            let [mut far, near] = next(m);
            if !finally && code[m].1.is_some_and(|i| op_name(i) == "gosub") {
                far = None;
            }
            todo.extend([far, near].into_iter().flatten().filter(|m| seen.insert(*m)));
        }
        seen
    };
    let (inside, _) = protected(n, body, &|m| code[m], next);
    // (the code of `finally` goes after the handler, which uses it too)
    let after = reach(body, false);
    let own: HashSet<usize> = reach(handler, true).difference(&after).copied().collect();
    if own.is_empty() {
        return;
    }
    let mut moved: Vec<usize> = order.iter().copied().filter(|m| own.contains(m)).collect();
    order.retain(|m| !own.contains(m));
    // then what is between the parts of the block without being protected
    let place = |m: &usize| order.iter().position(|o| o == m);
    if let (Some(first), Some(last)) = (place(&body), order.iter().rposition(|m| inside.contains(m))) {
        let between: Vec<usize> =
            order[first.min(last)..last].iter().copied().filter(|m| !inside.contains(m) && *m != n).collect();
        order.retain(|m| !between.contains(m));
        moved.extend(between);
    }
    if let Some(last) = order.iter().rposition(|m| inside.contains(m)) {
        order.splice(last + 1..last + 1, moved);
    } else {
        order.extend(moved);
    }
}

/// Put each `finally` block after what calls it for an exception
/// (`gosub; throw`), where QuickJS has it.
fn place_finally(code: &[(&[Insn], Option<&Insn>)], next: Edges, order: &mut Vec<usize>) {
    let calls = |n: usize| code[n].1.is_some_and(|b| b.op == Op::Gosub).then(|| next(n));
    let rethrows = |n: usize| matches!(code[n], ([i], None) if i.op == Op::Throw);
    let handlers: Vec<_> = order
        .iter()
        .filter(|n| code[**n].0.is_empty())
        .filter_map(|n| match calls(*n)? {
            [Some(block), Some(after)] if rethrows(after) => Some((block, after)),
            _ => None,
        })
        .collect();
    for (block, after) in handlers {
        // the parts that only the block leads to
        let (mut inside, mut todo) = (HashSet::from([block]), vec![block]);
        while let Some(n) = todo.pop() {
            todo.extend(next(n).into_iter().flatten().filter(|m| inside.insert(*m)));
        }
        loop {
            let shared: Vec<usize> = order
                .iter()
                .filter(|n| !inside.contains(n))
                .flat_map(|n| next(*n).into_iter().flatten())
                .filter(|m| *m != block && inside.contains(m))
                .collect();
            if shared.is_empty() {
                break;
            }
            shared.iter().for_each(|m| {
                inside.remove(m);
            });
        }
        if inside.contains(&after) {
            continue;
        }
        let moved: Vec<usize> = order.iter().copied().filter(|n| inside.contains(n)).collect();
        order.retain(|n| !inside.contains(n));
        let at = order.iter().position(|n| *n == after).map_or(order.len(), |k| k + 1);
        order.splice(at..at, moved);
    }
}

/// The parts of a function, for [`arrange`].
struct Graph<'a> {
    next: Edges<'a>,
    iterates: &'a dyn Fn(usize) -> bool,
    /// For what a loop does on the way out, the part it comes after.
    before: &'a [Option<usize>],
}

/// Put `nodes`, those that can be reached from `roots`, in the order of a
/// compiler: a loop is in one piece, starts where it is entered (`header` is
/// that of the loop the nodes are in), and the way out comes after it.
fn arrange(
    nodes: &[usize],
    roots: &[usize],
    header: Option<usize>,
    graph: &Graph,
    depth: usize,
    order: &mut Vec<usize>,
) {
    let next = graph.next;
    let place: HashMap<usize, usize> = nodes.iter().enumerate().map(|(k, n)| (*n, k)).collect();
    let local = |n: usize| next(n).map(|m| m.filter(|m| Some(*m) != header).and_then(|m| place.get(&m)).copied());
    let mut group = in_loops(nodes.len(), &|k| local(nodes[k]));
    let mut size = vec![0; nodes.len()];
    group.iter().for_each(|g| size[*g] += 1);
    for k in 0..nodes.len() {
        if let Some(b) = graph.before[nodes[k]].and_then(|b| place.get(&b)).filter(|b| size[group[**b]] > 1) {
            group[k] = group[*b];
        }
    }
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, g) in group.iter().enumerate() {
        members.entry(*g).or_default().push(k);
    }
    // what comes first is what is visited last
    let mut entered: HashMap<usize, usize> = HashMap::new();
    let mut done = Vec::new();
    for root in roots.iter().filter_map(|r| place.get(r)) {
        if entered.contains_key(&group[*root]) {
            continue;
        }
        entered.insert(group[*root], *root);
        let mut stack = vec![(group[*root], 0)];
        while let Some((g, step)) = stack.pop() {
            let Some(k) = members[&g].get(step / 2) else {
                done.push(g);
                continue;
            };
            stack.push((g, step + 1));
            if let Some(m) = local(nodes[*k])[step % 2] {
                if group[m] != g && !entered.contains_key(&group[m]) {
                    entered.insert(group[m], m);
                    stack.push((group[m], 0));
                }
            }
        }
    }
    for g in done.into_iter().rev() {
        let first = nodes[entered[&g]];
        let last = (graph.iterates)(first);
        if !last {
            order.push(first);
        }
        let rest: Vec<usize> = members[&g].iter().map(|k| nodes[*k]).filter(|n| *n != first).collect();
        if depth > 100 {
            order.extend(rest);
        } else if !rest.is_empty() {
            let inside: Vec<usize> = next(first).into_iter().flatten().collect();
            arrange(&rest, &inside, Some(first), graph, depth + 1, order);
        }
        if last {
            order.push(first);
        }
    }
}

/// The loop each node of a graph is in: nodes that can reach each other have
/// the same number.
fn in_loops(count: usize, next: Edges) -> Vec<usize> {
    // (Tarjan's algorithm)
    let mut number = vec![usize::MAX; count];
    let mut low = vec![0; count];
    let mut group = vec![usize::MAX; count];
    let (mut path, mut time) = (Vec::new(), 0);
    for root in 0..count {
        if number[root] != usize::MAX {
            continue;
        }
        let mut stack = vec![(root, 0)];
        while let Some((n, step)) = stack.pop() {
            if step == 0 {
                (number[n], low[n]) = (time, time);
                time += 1;
                path.push(n);
            }
            if step < 2 {
                stack.push((n, step + 1));
                match next(n)[step] {
                    Some(m) if number[m] == usize::MAX => stack.push((m, 0)),
                    Some(m) if group[m] == usize::MAX => low[n] = low[n].min(number[m]),
                    _ => {}
                }
                continue;
            }
            if low[n] == number[n] {
                while let Some(m) = path.pop() {
                    group[m] = n;
                    if m == n {
                        break;
                    }
                }
            }
            if let Some(&(parent, _)) = stack.last() {
                low[parent] = low[parent].min(low[n]);
            }
        }
    }
    group
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::value::AtomTable;
    use crate::bytecode::Flavor;

    type Way = fn(&mut Vec<Insn>, &mut Labels);

    const NO_ATOMS: AtomTable = AtomTable { user: Vec::new(), first_atom: 0, flavor: Flavor::Vanilla };
    const NOTHING: Constants = Constants { atoms: &NO_ATOMS, cpool: &[] };

    /// `way` on code whose targets are instruction numbers, as text.
    fn after(way: Way, mut code: Vec<Insn>) -> Vec<String> {
        let mut labels = (0..code.len()).map(|k| (k as u32, k)).collect();
        way(&mut code, &mut labels);
        shown(&code, &labels)
    }

    fn shown(code: &[Insn], labels: &Labels) -> Vec<String> {
        let text = |i: &Insn| match i.target.map(|t| labels[&t]) {
            Some(at) => format!("{} {at}", op_name(i)),
            None if i.arg != 0 => format!("{} {}", op_name(i), i.arg),
            None => op_name(i).to_string(),
        };
        code.iter().map(text).collect()
    }

    fn number(v: i32) -> Insn {
        ins(Op::PushI32, v)
    }

    fn maze() -> Vec<Insn> {
        // s = 5000; for (;;) { if (s === 6000) return 1; if (s === 5000) { a(); s = 6000 } }
        vec![
            number(5000),
            ins(Op::PutLoc, 2),
            // 2: the conditions
            number(6000),
            ins(Op::GetLoc, 2),
            ins(Op::StrictEq, 0),
            jump(Op::IfTrue, 18),
            // (never)
            number(7),
            ins(Op::Dup, 0),
            ins(Op::Lt, 0),
            jump(Op::IfTrue, 2),
            ins(Op::GetArg, 0),
            ins(Op::Call, 0),
            ins(Op::Drop, 0),
            number(6000),
            ins(Op::PutLoc, 2),
            jump(Op::Goto, 2),
            number(3),
            ins(Op::Throw, 0),
            // 18
            number(1),
            ins(Op::Return, 0),
        ]
    }

    #[test]
    fn flattened_code() {
        assert!(obfuscation(&maze()) > 0);
        let got = after(|c, l| _ = simplify(c, l, &[], &NOTHING), maze());
        assert_eq!(got, ["get_arg", "call", "drop", "push_i32 1", "return"]);
        // a variable that closures use is left alone
        let got = after(|c, l| _ = simplify(c, l, &[2], &NOTHING), maze());
        assert!(got.contains(&"get_loc 2".to_string()), "{got:?}");
    }

    /// let s = 5; for (;;) switch (s) { case 6: return 1; case 5: a(); s = 6; break; default: return }
    fn small_switch(numbers: [i32; 2]) -> Vec<Insn> {
        let [first, second] = numbers;
        vec![
            ins(Op::SetLocUninitialized, 2),
            number(first),
            ins(Op::PutLoc, 2),
            // 3: the value that is compared
            ins(Op::GetLocCheck, 2),
            ins(Op::Dup, 0),
            number(second),
            ins(Op::StrictEq, 0),
            jump(Op::IfTrue, 14),
            ins(Op::Dup, 0),
            number(first),
            ins(Op::StrictEq, 0),
            jump(Op::IfTrue, 17),
            ins(Op::Drop, 0),
            ins(Op::ReturnUndef, 0),
            // 14
            ins(Op::Drop, 0),
            number(1),
            ins(Op::Return, 0),
            // 17
            ins(Op::Drop, 0),
            ins(Op::GetArg, 0),
            ins(Op::Call, 0),
            ins(Op::Drop, 0),
            number(second),
            ins(Op::PutLocCheck, 2),
            jump(Op::Goto, 3),
        ]
    }

    #[test]
    fn switches_and_let() {
        let undone = |code: Vec<Insn>, captured: &[u16]| {
            let mut labels = (0..code.len()).map(|k| (k as u32, k)).collect();
            let mut code = code;
            simplify(&mut code, &mut labels, captured, &NOTHING);
            shown(&code, &labels)
        };
        for numbers in [[5, 6], [812_345, 734_567]] {
            let got = undone(small_switch(numbers), &[]);
            assert_eq!(got, ["get_arg", "call", "drop", "push_i32 1", "return"]);
            // closures use the variable, or something else does
            let got = undone(small_switch(numbers), &[2]);
            assert!(got.iter().any(|i| i.starts_with("get_loc")), "{got:?}");
            let mut other = small_switch(numbers);
            other[18] = ins(Op::GetLocCheck, 2);
            let got = undone(other, &[]);
            assert!(got.iter().any(|i| i.starts_with("get_loc")), "{got:?}");
        }
        // small numbers are no sign of obfuscation
        assert_eq!(obfuscation(&small_switch([5, 6])), 0);
    }

    #[test]
    fn ordinary_code_is_not_obfuscated() {
        // while (x < 100000) x += 65537;  if (x === 70000) ...;  if (0) ...
        let code = [
            ins(Op::GetLoc, 0),
            number(100_000),
            ins(Op::Lt, 0),
            jump(Op::IfFalse, 4),
            ins(Op::GetLoc, 0),
            number(70_000),
            ins(Op::StrictEq, 0),
            jump(Op::IfFalse, 8),
            number(0),
            jump(Op::IfFalse, 10),
            ins(Op::ReturnUndef, 0),
        ];
        assert_eq!(obfuscation(&code), 0);
        // if (x < x) ...
        let odd = [ins(Op::GetLoc, 0), ins(Op::GetLoc, 0), ins(Op::Lt, 0), jump(Op::IfFalse, 4)];
        assert!((1..SIGNS).contains(&obfuscation(&odd)));
    }

    #[test]
    fn shared_ends() {
        // if (a) goto 4; if (b) goto 4; goto 6; 4: return 0; 6: return 1
        let code = || {
            vec![
                ins(Op::GetArg, 1),
                jump(Op::IfTrue, 5),
                ins(Op::GetArg, 2),
                jump(Op::IfTrue, 5),
                jump(Op::Goto, 7),
                number(9),
                ins(Op::Return, 0),
                number(1),
                ins(Op::Return, 0),
            ]
        };
        let got = after(exits_last, code());
        let expected =
            ["get_arg 1", "if_true 6", "get_arg 2", "if_true 6", "push_i32 1", "return", "push_i32 9", "return"];
        assert_eq!(got, expected);
        let got = after(|c, l| copy_exits(c, l, false), code());
        assert_eq!(got[..4], ["get_arg 1", "if_false 4", "push_i32 9", "return"]);
        assert_eq!(got[4..], ["get_arg 2", "if_false 8", "push_i32 9", "return", "push_i32 1", "return"]);
    }

    #[test]
    fn jumps_to_an_end() {
        // the value of `return` in `try`, after `finally`
        let code = vec![number(4), jump(Op::Goto, 4), number(5), ins(Op::Throw, 0), ins(Op::Return, 0)];
        assert_eq!(after(|c, l| straighten(c, l, false), code.clone()), ["push_i32 4", "return"]);
        // (nothing in a script says `return`)
        assert_eq!(after(|c, l| straighten(c, l, true), code), ["push_i32 4", "return"]);
    }

    /// Any code gives code, with its jumps inside it, in limited time.
    #[test]
    fn noise() {
        let mut state = 1u64;
        let mut random = |n: u32| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u32 % n
        };
        let ops = [
            Op::PushI32,
            Op::PutLoc,
            Op::GetLoc,
            Op::StrictEq,
            Op::Sub,
            Op::Drop,
            Op::Dup,
            Op::Return,
            Op::Goto,
            Op::IfTrue,
            Op::IfFalse,
            Op::Catch,
            Op::Gosub,
            Op::Ret,
            Op::Throw,
            Op::SetLoc,
            Op::IteratorClose,
            Op::IsUndefinedOrNull,
            Op::Undefined,
            Op::GetLocCheck,
            Op::PushI32,
            Op::PutLoc,
            Op::GetLoc,
        ];
        for _ in 0..4000 {
            let n = 1 + random(40);
            let code: Vec<Insn> = (0..n)
                .map(|_| match ops[random(ops.len() as u32) as usize] {
                    op @ (Op::Goto | Op::IfTrue | Op::IfFalse | Op::Catch | Op::Gosub) => jump(op, random(n)),
                    Op::PushI32 => number(5000 + random(4) as i32),
                    op => ins(op, random(3) as i32),
                })
                .collect();
            let ways: [Way; 4] = [
                |c, l| _ = simplify(c, l, &[], &NOTHING),
                |c, l| straighten(c, l, false),
                exits_last,
                |c, l| copy_exits(c, l, false),
            ];
            for way in ways {
                after(way, code.clone());
            }
        }
    }
}
