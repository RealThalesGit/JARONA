//! The other ways obfuscators find the next statement, turned into the one
//! that [`super::flow`] follows: a variable with a large number, compared in
//! conditions.
//!
//! - `let` for the variable, whose reads check that it has a value;
//! - `switch (state) { case 5: ... }`;
//! - `order = "2|0|1".split("|"), i = 0; while (true) { switch (order[i++]) {
//!   case "0": ... } }`, or `item = order[i++]; if (item === "0") ...`.
//!
//! People write the second one too.  Nothing changes unless the order of all
//! the statements is found, and with it the variable goes away.

use super::flow::{compute, ins, op_name, remove, unflatten, Labels, MANY};
use crate::bytecode::insn::Insn;
use crate::bytecode::opcodes::{Fmt, Op};
use crate::bytecode::value::{AtomTable, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Added to small numbers, which could be those of anything.
const LARGE: i32 = 1 << 20;
/// `arg2` of an `inc_loc` made here: `reorder` counts with it.
pub const STEP: u32 = u32::MAX;
/// `arg2` of what stands for a way out of the code being put in order.
const EXIT: u32 = u32::MAX - 1;
/// Variables tried in one function, and functions with more are left alone.
const TRIED: usize = 64;

/// What the constants of a function are.
pub struct Constants<'a> {
    pub atoms: &'a AtomTable,
    pub cpool: &'a [Value],
}

impl Constants<'_> {
    fn text(&self, i: &Insn) -> Option<String> {
        match i.op {
            Op::PushAtomValue => Some(self.atoms.text(i.atom)),
            Op::PushConst => match self.cpool.get(usize::try_from(i.arg).ok()?)? {
                Value::String(s) if s.is_well_formed() => Some(s.to_string_lossy()),
                _ => None,
            },
            _ => None,
        }
    }
}

/// `order = "2|0|1".split("|")`
struct List {
    /// The instructions that make it.
    from: usize,
    to: usize,
    variable: i32,
    items: Vec<String>,
}

fn lists(code: &[Insn], constants: &Constants) -> Vec<List> {
    let is_split = |i: &Insn| constants.atoms.text(i.atom) == "split";
    let mut found = Vec::new();
    for (k, text) in code.iter().enumerate().filter_map(|(k, i)| Some((k, constants.text(i)?))) {
        let after = match &code[k + 1..] {
            [f, ..] if f.op == Op::GetField2 && is_split(f) => k + 2,
            [n, f, ..] if f.op == Op::GetArrayEl2 && constants.text(n).as_deref() == Some("split") => k + 3,
            _ => continue,
        };
        let Some([separator, call, store, ..]) = code.get(after..) else { continue };
        let Some(separator) = constants.text(separator).filter(|s| !s.is_empty()) else { continue };
        if call.op != Op::CallMethod || call.arg != 1 || !stores(store) {
            continue;
        }
        let items: Vec<String> = text.split(&separator).map(String::from).collect();
        if (2..LARGE as usize).contains(&items.len()) {
            found.push(List { from: k, to: after + 3, variable: store.arg, items });
        }
    }
    found
}

/// Does `i` take a value off the stack for a local variable?
fn stores(i: &Insn) -> bool {
    matches!(i.op, Op::PutLoc | Op::PutLocCheck | Op::PutLocCheckInit)
}

fn reads(i: &Insn) -> bool {
    matches!(i.op, Op::GetLoc | Op::GetLocCheck)
}

/// `order[i++]`: the variable `i`.
fn next_item(code: &[Insn], k: usize, list: i32) -> Option<i32> {
    let [order, index, step, store, get, ..] = code.get(k..)? else { return None };
    let ops = reads(order) && reads(index) && step.op == Op::PostInc && stores(store) && get.op == Op::GetArrayEl;
    (ops && order.arg == list && store.arg == index.arg && index.arg != list).then_some(index.arg)
}

/// Does `code` find its next statement in a list?
pub fn has_list(code: &[Insn], constants: &Constants) -> bool {
    lists(code, constants).iter().any(|l| (0..code.len()).any(|k| next_item(code, k, l.variable).is_some()))
}

/// Does a variable get at least `enough` large numbers it is compared with?
pub fn compares_numbers(code: &[Insn], enough: usize) -> bool {
    const ANY: i32 = -1;
    let large = |i: &Insn| (i.op == Op::PushI32 && i.arg.unsigned_abs() > 0xffff).then_some(i.arg);
    let mut given: HashMap<i32, HashSet<i32>> = HashMap::new();
    for w in code.windows(3) {
        let store = if w[1].op == Op::Dup { &w[2] } else { &w[1] };
        // (`v = a ? 5 : 6` jumps to it)
        if let (Some(v), true) = (large(&w[0]), stores(store) || store.op == Op::Goto) {
            let variable = if stores(store) { store.arg } else { ANY };
            given.entry(variable).or_default().insert(v);
        }
    }
    if given.values().map(|g| g.len()).sum::<usize>() < enough {
        return false;
    }
    let is_given = |v: i32, n: i32| [v, ANY].iter().any(|v| given.get(v).is_some_and(|g| g.contains(&n)));
    let mut compared: HashMap<i32, HashSet<i32>> = HashMap::new();
    // (the variable whose value `switch` keeps)
    let mut kept = None;
    for w in code.windows(3) {
        if reads(&w[0]) && w[1].op == Op::Dup {
            kept = Some(w[0].arg);
        }
        if !["strict_eq", "eq", "sub", "xor", "strict_neq", "neq"].contains(&op_name(&w[2])) {
            continue;
        }
        let (number, other) = if large(&w[0]).is_some() { (&w[0], &w[1]) } else { (&w[1], &w[0]) };
        let variable = if other.op == Op::Dup { kept } else { reads(other).then_some(other.arg) };
        if let (Some(v), Some(variable)) = (large(number), variable) {
            if is_given(variable, v) {
                let numbers = compared.entry(variable).or_default();
                numbers.insert(v);
                if numbers.len() >= enough {
                    return true;
                }
            }
        }
    }
    false
}

/// Put in order the statements that one more variable hides, none of `skip`.
/// Which one is also returned.
pub fn undo(
    code: &[Insn],
    labels: &Labels,
    captured: &[u16],
    constants: &Constants,
    limit: usize,
    skip: &[i32],
) -> Option<(i32, Vec<Insn>, Labels)> {
    // (`eval` can read all variables)
    if code.len() >= MANY || code.iter().any(|i| op_name(i).contains("eval")) {
        return None;
    }
    let own = |v: i32| u16::try_from(v).is_ok_and(|v| !captured.contains(&v));
    let wanted = |v: i32| own(v) && !skip.contains(&v);
    // what decides the next statement, and the list it is in
    let mut found: Vec<(i32, Option<i32>)> = Vec::new();
    for list in lists(code, constants) {
        let index = (0..code.len()).find_map(|k| next_item(code, k, list.variable));
        found.extend(index.filter(|i| wanted(*i) && own(list.variable)).map(|i| (i, Some(list.variable))));
    }
    // variables compared with numbers, and set more than once
    let mut compared = BTreeSet::new();
    for w in code.windows(3) {
        let number = |i: &Insn| i.op == Op::PushI32;
        if reads(&w[0]) && (number(&w[1]) || w[1].op == Op::Dup && number(&w[2])) {
            compared.insert(w[0].arg);
        } else if number(&w[0]) && reads(&w[1]) {
            compared.insert(w[1].arg);
        }
    }
    let set = |v: i32| code.iter().filter(|i| stores(i) && i.arg == v).count() > 1;
    found.extend(compared.into_iter().filter(|v| wanted(*v) && set(*v)).map(|v| (v, None)));
    found.truncate(TRIED);
    // one can be in a statement of another: from the inside
    let work = Work { code: code.to_vec(), labels: labels.clone() };
    found.sort_by_cached_key(|(v, _)| work.region(*v).map_or(usize::MAX, |(from, to)| to - from));
    found.into_iter().find_map(|(v, list)| {
        let mut new = Work { code: code.to_vec(), labels: labels.clone() };
        new.plain(v)?;
        let (code, labels) = match list {
            Some(list) => {
                new.plain(list)?;
                let item = new.item(list, v);
                if let Some(item) = item {
                    own(item).then_some(())?;
                    new.plain(item)?;
                }
                // (the instructions have moved)
                let list = lists(&new.code, constants).into_iter().find(|l| l.variable == list)?;
                new.follow_list(&list, v, item, constants)?;
                new.put_in_order(v, captured, limit)?
            }
            None => {
                new.follow_number(v)?;
                new.put_in_order(v, captured, limit).filter(|(c, _)| c.len() <= code.len())?
            }
        };
        Some((v, code, labels))
    })
}

struct Work {
    code: Vec<Insn>,
    labels: Labels,
}

/// What is on the stack.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Other,
    /// The place of a handler.
    Handler,
    /// The value that `switch` compares; is the variable still the same?
    Held(bool),
}

/// Where the values that `switch` compares are used.
struct Uses {
    copies: Vec<usize>,
    drops: Vec<usize>,
}

impl Work {
    fn targets(&self) -> HashSet<usize> {
        self.code.iter().filter_map(|i| i.target).filter_map(|t| self.labels.get(&t)).copied().collect()
    }

    fn target(&self, k: usize) -> Option<usize> {
        self.labels.get(&self.code[k].target?).copied()
    }

    /// The statements in order, if that takes `v` away.
    fn put_in_order(self, v: i32, captured: &[u16], limit: usize) -> Option<(Vec<Insn>, Labels)> {
        let (from, to) = self.region(v)?;
        // the region by itself: its ways out are ends of the code
        let exit = |n: usize| Insn { arg2: EXIT, ..ins(Op::ReturnUndef, n as i32) };
        let mut code = self.code[from..to].to_vec();
        let mut exits = vec![to];
        code.push(exit(0));
        let mut labels = Labels::new();
        for i in &self.code[from..to] {
            let Some(t) = i.target else { continue };
            let at = *self.labels.get(&t)?;
            let inside = if (from..=to).contains(&at) {
                at - from
            } else {
                exits.push(at);
                code.push(exit(exits.len() - 1));
                code.len() - 1
            };
            labels.entry(t).or_insert(inside);
        }
        let (mut new, mut own) = unflatten(&code, &labels, captured, Some(u16::try_from(v).ok()?), limit)?;
        compute(&mut new, &mut own);
        let left = |i: &Insn| i.arg == v && op_name(i).contains("loc");
        if new.iter().any(left) {
            return None;
        }
        // back in the function
        if new.last().is_some_and(|i| i.arg2 == EXIT && i.arg == 0) {
            new.pop();
        }
        let (length, before) = (new.len(), to - from);
        let place = |at: usize| if at >= to { at - before + length } else { at };
        let mut labels: Labels =
            self.labels.iter().filter(|l| *l.1 <= from || *l.1 >= to).map(|(l, at)| (*l, place(*at))).collect();
        let mut fresh = self.labels.keys().max().map_or(0, |l| l + 1);
        let mut add = |at: usize| {
            labels.insert(fresh, at);
            fresh += 1;
            fresh - 1
        };
        let exits: Vec<u32> = exits.into_iter().map(|at| add(place(at))).collect();
        let mut moved = HashMap::new();
        for i in &mut new {
            if i.arg2 == EXIT {
                *i = Insn { target: Some(*exits.get(i.arg as usize)?), ..ins(Op::Goto, 0) };
            } else if let Some(t) = i.target {
                let at = *own.get(&t)?;
                i.target = Some(*moved.entry(t).or_insert_with(|| add(from + at)));
            }
        }
        let mut code = self.code;
        code.splice(from..to, new);
        // a jump back to a jump would look like a loop: it goes to the end
        let next = |at: &usize| {
            let i = code.get(*at).filter(|i| i.op == Op::Goto)?;
            labels.get(&i.target?).copied()
        };
        let mut ends = Vec::new();
        for (k, i) in code.iter().enumerate() {
            let Some(at) = i.target.and_then(|t| labels.get(&t)).copied() else { continue };
            let end = std::iter::successors(Some(at), next).take(TRIED).last().unwrap_or(at);
            if at < k && end != at {
                ends.push((k, end));
            }
        }
        for (k, end) in ends {
            code[k].target = Some(fresh);
            labels.insert(fresh, end);
            fresh += 1;
        }
        compute(&mut code, &mut labels);
        Some((code, labels))
    }

    /// The instructions around those with `v` that nothing else jumps into.
    fn region(&self, v: i32) -> Option<(usize, usize)> {
        let mentions = |i: &Insn| i.arg == v && op_name(i).contains("loc");
        let first = self.code.iter().position(mentions)?;
        // (the number it starts with)
        let (mut from, mut to) = (first.checked_sub(1)?, self.code.iter().rposition(mentions)? + 1);
        loop {
            let old = (from, to);
            for (k, i) in self.code.iter().enumerate() {
                let Some(at) = i.target.and_then(|t| self.labels.get(&t)).copied() else { continue };
                let inside = (from..to).contains(&k);
                let missing = if inside && matches!(i.op, Op::Catch | Op::Gosub) {
                    at
                } else if !inside && from < at && at < to {
                    k
                } else {
                    continue;
                };
                (from, to) = (from.min(missing), to.max(missing + 1));
            }
            if (from, to) == old {
                return Some((from, to));
            }
        }
    }

    /// Read and write `v` without checks, if it always has a value then.
    fn plain(&mut self, v: i32) -> Option<()> {
        let is = |i: &Insn, op: Op| i.op == op && i.arg == v;
        let mut seen = vec![false; self.code.len()];
        for start in 0..self.code.len() {
            if !is(&self.code[start], Op::SetLocUninitialized) {
                continue;
            }
            // (an exception can lead to a handler around)
            let handlers = (0..start).filter(|k| self.code[*k].op == Op::Catch).filter_map(|k| self.target(k));
            let mut todo: Vec<usize> = handlers.chain([start + 1]).collect();
            while let Some(k) = todo.pop() {
                let Some(i) = self.code.get(k) else { continue };
                if std::mem::replace(&mut seen[k], true) || is(i, Op::PutLoc) || is(i, Op::PutLocCheckInit) {
                    continue;
                }
                if is(i, Op::GetLocCheck) || is(i, Op::PutLocCheck) {
                    return None;
                }
                todo.extend(self.target(k));
                if i.op != Op::Goto && !i.leaves() && i.op != Op::Ret {
                    todo.push(k + 1);
                }
            }
        }
        for i in self.code.iter_mut().filter(|i| i.arg == v) {
            i.op = match i.op {
                Op::GetLocCheck => Op::GetLoc,
                Op::PutLocCheck | Op::PutLocCheckInit => Op::PutLoc,
                op => op,
            };
        }
        let mut gone: Vec<bool> = self.code.iter().map(|i| is(i, Op::SetLocUninitialized)).collect();
        // `dup; put_loc v; drop`
        let targets = self.targets();
        for k in 1..self.code.len().saturating_sub(1) {
            let [copy, store, drop] = &self.code[k - 1..k + 2] else { continue };
            let whole = !targets.contains(&k) && !targets.contains(&(k + 1));
            if whole && copy.op == Op::Dup && is(store, Op::PutLoc) && drop.op == Op::Drop {
                (gone[k - 1], gone[k + 1]) = (true, true);
            }
        }
        remove(&mut self.code, &mut self.labels, &gone);
        self.store_first(v);
        Some(())
    }

    /// `v = a ? 5 : 6` -> `if (a) v = 5; else v = 6`
    fn store_first(&mut self, v: i32) {
        let is_number = |i: &Insn| i.op == Op::PushI32;
        let mut sources: HashMap<usize, Vec<usize>> = HashMap::new();
        for k in 0..self.code.len() {
            if let Some(t) = self.target(k) {
                sources.entry(t).or_default().push(k);
            }
        }
        let mut stores: Vec<usize> = (1..self.code.len())
            .filter(|k| self.code[*k].op == Op::PutLoc && self.code[*k].arg == v && sources.contains_key(k))
            .filter(|k| {
                let gives = |s: &usize| {
                    self.code[*s].op == Op::Goto && *s > 0 && is_number(&self.code[*s - 1]) && !sources.contains_key(s)
                };
                let before = &self.code[*k - 1];
                sources[k].iter().all(gives) && (is_number(before) || before.op == Op::Goto || before.leaves())
            })
            .collect();
        // where the jumps to each store go now: past it
        let fresh = self.labels.keys().max().map_or(0, |l| l + 1);
        let mut added = Vec::new();
        stores.reverse();
        for (fresh, k) in (fresh..).zip(stores) {
            self.labels.insert(fresh, k + 1);
            for &s in &sources[&k] {
                self.code[s].target = Some(fresh);
                added.push(s);
            }
        }
        // (from the last one, for the others to keep their places)
        added.sort_unstable();
        for s in added.into_iter().rev() {
            self.labels.values_mut().filter(|l| **l >= s).for_each(|l| *l += 1);
            self.code.insert(s, ins(Op::PutLoc, v));
        }
    }

    /// Follow the values that the instructions `starts` leave on the stack.
    /// `None` if they are used for anything but comparing them, or after `v`
    /// changed.
    fn uses(&self, starts: &HashSet<usize>, v: i32) -> Option<Uses> {
        const HIGHEST: usize = 256;
        let mut before: Vec<Option<Vec<Slot>>> = vec![None; self.code.len()];
        before[0] = Some(Vec::new());
        let mut todo = vec![0];
        while let Some(k) = todo.pop() {
            let mut stack = before[k].clone()?;
            let i = &self.code[k];
            let info = i.op.info();
            let more = if matches!(info.fmt, Fmt::npop | Fmt::npop_u16) { usize::try_from(i.arg).ok()? } else { 0 };
            match i.op {
                Op::Dup => stack.push(match stack.last()? {
                    Slot::Handler => return None,
                    _ => Slot::Other,
                }),
                Op::Drop => {
                    stack.pop()?;
                }
                Op::NipCatch => {
                    stack.pop().filter(|s| *s == Slot::Other)?;
                    while stack.pop()? != Slot::Handler {}
                    stack.push(Slot::Other);
                }
                Op::Catch => stack.push(Slot::Handler),
                _ => {
                    let rest = stack.len().checked_sub(usize::from(info.n_pop) + more)?;
                    if stack[rest..].iter().any(|s| matches!(s, Slot::Held(_))) {
                        return None;
                    }
                    stack.truncate(rest);
                    let made = if starts.contains(&k) { Slot::Held(true) } else { Slot::Other };
                    stack.extend((0..info.n_push).map(|_| made));
                }
            }
            if i.arg == v && matches!(i.op, Op::PutLoc | Op::SetLoc) {
                for s in stack.iter_mut().filter(|s| matches!(s, Slot::Held(_))) {
                    *s = Slot::Held(false);
                }
            }
            if stack.len() > HIGHEST {
                return None;
            }
            let mut next = Vec::new();
            if i.target.is_some() {
                let mut there = stack.clone();
                match i.op {
                    Op::Goto | Op::IfTrue | Op::IfFalse => {}
                    // the exception, the address to return to
                    Op::Catch => *there.last_mut()? = Slot::Other,
                    Op::Gosub => there.push(Slot::Other),
                    _ => return None,
                }
                next.push((self.target(k)?, there));
            }
            if i.op != Op::Goto && !i.leaves() && i.op != Op::Ret {
                next.push((k + 1, stack));
            }
            for (to, stack) in next {
                let there = before.get_mut(to)?;
                let Some(old) = there else {
                    *there = Some(stack);
                    todo.push(to);
                    continue;
                };
                if old.len() != stack.len() {
                    return None;
                }
                let mut changed = false;
                for (a, b) in old.iter_mut().zip(stack) {
                    match (*a, b) {
                        (Slot::Held(true), Slot::Held(false)) => (*a, changed) = (b, true),
                        (Slot::Held(_), Slot::Held(_)) => {}
                        (a, b) if a == b => {}
                        _ => return None,
                    }
                }
                if changed {
                    todo.push(to);
                }
            }
        }
        let top = |k: usize| before[k].as_ref().and_then(|s| s.last()).copied();
        let of = |op: Op| (0..self.code.len()).filter(move |k| self.code[*k].op == op);
        let copies: Vec<usize> = of(Op::Dup).filter(|k| matches!(top(*k), Some(Slot::Held(_)))).collect();
        if copies.iter().any(|k| top(*k) != Some(Slot::Held(true))) {
            return None;
        }
        Some(Uses { copies, drops: of(Op::Drop).filter(|k| matches!(top(*k), Some(Slot::Held(_)))).collect() })
    }

    /// Compare `v` itself where `switch` compares a copy of it, and make its
    /// numbers large.
    fn follow_number(&mut self, v: i32) -> Option<()> {
        let is_read = |i: &Insn| i.op == Op::GetLoc && i.arg == v;
        let switches: HashSet<usize> = (0..self.code.len().saturating_sub(1))
            .filter(|k| is_read(&self.code[*k]) && self.code[k + 1].op == Op::Dup)
            .collect();
        if !switches.is_empty() {
            let uses = self.uses(&switches, v)?;
            let mut gone = vec![false; self.code.len()];
            for k in uses.copies {
                self.code[k] = ins(Op::GetLoc, v);
            }
            for k in uses.drops.into_iter().chain(switches) {
                gone[k] = true;
            }
            remove(&mut self.code, &mut self.labels, &gone);
        }
        // all it is given, and all it is compared with
        let targets = self.targets();
        let mut numbers = Vec::new();
        let (mut first_test, mut last_store) = (usize::MAX, 0);
        for (k, i) in self.code.iter().enumerate().filter(|(_, i)| i.arg == v && op_name(i).contains("loc")) {
            let number = |k: usize| self.code.get(k).is_some_and(|i| i.op == Op::PushI32);
            let test = |k: usize| {
                let equality = ["strict_eq", "strict_neq", "eq", "neq"];
                !targets.contains(&k) && self.code.get(k).is_some_and(|i| equality.contains(&op_name(i)))
            };
            match i.op {
                Op::PutLoc if k > 0 && number(k - 1) && !targets.contains(&k) => {
                    last_store = k;
                    numbers.push(k - 1);
                }
                Op::GetLoc if number(k + 1) && !targets.contains(&(k + 1)) && test(k + 2) => {
                    first_test = first_test.min(k);
                    numbers.push(k + 1);
                }
                Op::GetLoc if k > 0 && number(k - 1) && !targets.contains(&k) && test(k + 1) => {
                    first_test = first_test.min(k);
                    numbers.push(k - 1);
                }
                _ => return None,
            }
        }
        // (the statements choose the next one, for conditions before them)
        if last_store < first_test {
            return None;
        }
        if numbers.iter().any(|k| self.code[*k].arg.unsigned_abs() < 1000) {
            if numbers.iter().any(|k| self.code[*k].arg.unsigned_abs() >= LARGE as u32 / 2) {
                return None;
            }
            for k in numbers {
                self.code[k].arg += LARGE;
            }
        }
        Some(())
    }

    /// `item = list[index++]`: the variable `item`.
    fn item(&self, list: i32, index: i32) -> Option<i32> {
        let start = (0..self.code.len()).find(|k| next_item(&self.code, *k, list) == Some(index))?;
        let store = self.code.get(start + 5)?;
        (stores(store) || store.op == Op::SetLoc).then_some(store.arg)
    }

    /// Compare `index` with places in the list, not the items with strings.
    fn follow_list(&mut self, list: &List, index: i32, item: Option<i32>, constants: &Constants) -> Option<()> {
        let starts: Vec<usize> =
            (0..self.code.len()).filter(|k| next_item(&self.code, *k, list.variable) == Some(index)).collect();
        let &[start] = &starts[..] else { return None };
        let targets = self.targets();
        let whole = |from: usize, to: usize| (from + 1..to).all(|k| !targets.contains(&k));
        let next = start + 5 + usize::from(item.is_some());
        if !whole(start, next) || !whole(list.from, list.to) || item == Some(index) || item == Some(list.variable) {
            return None;
        }
        let mut gone = vec![false; self.code.len()];
        let mut copies = Vec::new();
        // all that these variables are for
        for (k, i) in self.code.iter().enumerate() {
            let known = (start..next).contains(&k) || (list.from..list.to).contains(&k);
            if known || !op_name(i).contains("loc") {
                continue;
            }
            if Some(i.arg) == item {
                if i.op != Op::GetLoc {
                    return None;
                }
                copies.push(k);
            }
            if i.arg != list.variable && i.arg != index {
                continue;
            }
            let zero = k > 0 && self.code[k - 1].op == Op::PushI32 && self.code[k - 1].arg == 0;
            if i.op != Op::PutLoc || i.arg != index || !zero || targets.contains(&k) {
                return None;
            }
            // (the item is still the last one until it gets the next)
            let restarts = k < start && (k + 1..start).all(|k| (list.from..list.to).contains(&k));
            if item.is_some() && !restarts {
                return None;
            }
        }
        // `switch` keeps the item, or a copy of the variable, on the stack
        // (`if ((item = list[index++]) === "0")` uses it at once)
        if item.is_some() && self.code[start + 5].op == Op::SetLoc {
            copies.push(start + 5);
        }
        let switches: HashSet<usize> = if item.is_none() {
            HashSet::from([start + 4])
        } else {
            copies.iter().copied().filter(|k| self.code.get(k + 1).is_some_and(|i| i.op == Op::Dup)).collect()
        };
        copies.retain(|k| !switches.contains(k));
        let uses = self.uses(&switches, index)?;
        for k in 1..self.code.len() {
            if self.code[k].op == Op::PutLoc && self.code[k].arg == index && self.code[k - 1].op == Op::PushI32 {
                self.code[k - 1].arg = LARGE;
            }
        }
        for &k in uses.copies.iter().chain(&copies) {
            let [_, item, test, ..] = &self.code[k..] else { return None };
            if !whole(k, k + 3) || !matches!(op_name(test), "strict_eq" | "strict_neq") {
                return None;
            }
            let item = constants.text(item)?;
            let mut places = list.items.iter().enumerate().filter(|(_, i)| **i == item).map(|(n, _)| n as i32);
            // (the index is that of the next item by then)
            let place = places.next().map_or(-1, |n| n + 1);
            if places.next().is_some() {
                return None;
            }
            self.code[k] = ins(Op::GetLoc, index);
            self.code[k + 1] = ins(Op::PushI32, LARGE + place);
        }
        self.code[start] = Insn { arg2: STEP, ..ins(Op::IncLoc, index) };
        let made = list.from..list.to;
        let switches = switches.into_iter().filter(|k| *k >= next);
        for k in uses.drops.into_iter().chain(switches).chain(start + 1..next).chain(made) {
            gone[k] = copies.last() != Some(&k);
        }
        remove(&mut self.code, &mut self.labels, &gone);
        Some(())
    }
}
