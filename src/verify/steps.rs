//! What a function does after what.  It is the same however its conditions and
//! loops are written.

use super::{constant, constant_left, reachable};
use crate::bytecode::insn::{Code, Insn};
use crate::bytecode::opcodes::Op;
use crate::bytecode::value::Program;
use std::collections::{BTreeSet, HashSet};

/// Each step of the code, with the ones that can follow it.
pub(super) fn steps(prog: &Program, code: &Code) -> BTreeSet<String> {
    let steps = Steps { prog, code };
    let live: HashSet<u32> = reachable(code).iter().map(|i| i.pc).collect();
    let mut found = BTreeSet::from([format!("first {}", steps.after(0, None).0)]);
    for (k, _) in code.insns.iter().enumerate().filter(|(_, i)| live.contains(&i.pc)) {
        match steps.at(k) {
            Step::None | Step::Known(_) | Step::End(_) => {}
            Step::Then(what) => {
                found.insert(format!("{what}, then {}", steps.after(k + 1, None).0));
            }
            Step::Tail(what) => {
                found.insert(format!("{what}, then the end"));
            }
            Step::Test { what, yes, no } => {
                for (value, to) in [(true, yes), (false, no)] {
                    // (two steps: the first may be the same for both)
                    let (after, next) = steps.after(to, steps.is_copy(k).then_some(value == steps.is_plain(k)));
                    let second = next.map_or(String::new(), |k| format!(", then {}", steps.after(k, None).0));
                    found.insert(format!("{what} is {value}, then {after}{second}"));
                }
            }
        }
    }
    found
}

/// What an instruction does.
enum Step {
    /// Nothing to see.
    None,
    Then(String),
    /// `return f()`
    Tail(String),
    /// Nothing comes after it.
    End(String),
    /// A condition, and where the code goes on.
    Test {
        what: &'static str,
        yes: usize,
        no: usize,
    },
    /// A condition that always has the same value.
    Known(usize),
}

/// The instructions that change a variable.  (Those for `let` have longer
/// names.)
const STORES: [&str; 6] = ["put_loc", "put_arg", "put_var_ref", "set_loc", "set_arg", "set_var_ref"];

/// The end of a function, with `return;` or without one.
const NO_VALUE: &str = "the end, without a value";

/// What can come between leaving a `try` or a `for of` and the `return`.
const CLOSING: [&str; 16] = [
    "gosub",
    "nip",
    "rot3r",
    "undefined",
    "iterator_close",
    "async_iterator_close",
    "swap",
    "get_field2",
    "dup",
    "is_undefined_or_null",
    "if_true",
    "call_method",
    "iterator_check_object",
    "await",
    "goto",
    "drop",
];

#[derive(PartialEq)]
enum Made {
    Constant,
    Sum,
    Other,
}

struct Steps<'a> {
    prog: &'a Program,
    code: &'a Code,
}

impl Steps<'_> {
    fn name(&self, k: usize) -> &'static str {
        self.code.insns.get(k).map_or("", |i| i.op.info().name)
    }

    /// Where the jump at `k` goes.
    fn target(&self, k: usize) -> usize {
        self.code.insns[k].target.map_or(k + 1, |t| self.code.index_of(t))
    }

    /// Does the value that the jump at `k` tests stay on the stack?
    fn is_copy(&self, k: usize) -> bool {
        k > 0 && self.code.insns[k - 1].op == Op::Dup
    }

    /// The comparison that the jump at `k` depends on, and the number of `!`
    /// between them.
    fn tested(&self, k: usize) -> (Option<usize>, usize) {
        let (mut at, mut nots) = (k, 0);
        while at > 0 && matches!(self.name(at - 1), "lnot" | "dup") {
            at -= 1;
            nots += usize::from(self.name(at) == "lnot");
        }
        (at.checked_sub(1), nots)
    }

    /// The name of a condition, and whether that is its opposite.
    fn condition(&self, k: Option<usize>) -> (&'static str, bool) {
        const OTHER: &str = "a condition";
        let Some(k) = k else { return (OTHER, false) };
        let code = &self.code.insns[..k];
        // `typeof x == "function"` has an instruction
        let is_type = code.iter().rev().take(2).any(|i| i.op == Op::Typeof);
        let near: Vec<&Insn> = code[k.saturating_sub(100)..].iter().collect();
        let (less, more) = if constant_left(&near, self.code.insns[k].pc) { ("`>`", "`<`") } else { ("`<`", "`>`") };
        match self.name(k) {
            "strict_eq" | "eq" if is_type => (OTHER, false),
            "strict_neq" | "neq" if is_type => (OTHER, true),
            "strict_eq" | "is_undefined" | "is_null" => ("`===`", false),
            "strict_neq" => ("`===`", true),
            "eq" | "is_undefined_or_null" => ("`==`", false),
            "neq" => ("`==`", true),
            "lt" => (less, false),
            "gte" => (less, true),
            "gt" => (more, false),
            "lte" => (more, true),
            _ => (OTHER, false),
        }
    }

    /// Is the condition of the jump at `k` true when what it tests is?
    fn is_plain(&self, k: usize) -> bool {
        let (at, nots) = self.tested(k);
        !self.condition(at).1 ^ (nots % 2 == 1)
    }

    /// What the value that the instruction at `k` leaves on the stack is made
    /// of.  (`1 + 2` is written `3`, and directives are not values.)
    fn value(&self, k: usize) -> Made {
        const LONGEST: usize = 200;
        // (`a = b` used as a value: a copy is stored)
        let k = if k > 0 && self.name(k) == "dup" { k - 1 } else { k };
        let sum = matches!(self.name(k), "add" | "sub" | "mul" | "inc" | "dec" | "post_inc" | "post_dec");
        let mut wanted = 1;
        for i in self.code.insns[..=k].iter().rev().take(LONGEST) {
            let known = match i.op {
                Op::PushAtomValue if self.prog.atoms.text(i.atom).starts_with("use str") => return Made::Other,
                Op::PushI32 | Op::PushAtomValue | Op::PushConst => true,
                _ => matches!(i.op.info().name, "add" | "sub" | "mul" | "shl" | "neg" | "push_empty_string"),
            };
            if !known {
                break;
            }
            wanted += i32::from(i.op.info().n_pop) - i32::from(i.op.info().n_push);
            if wanted == 0 {
                return Made::Constant;
            }
        }
        if sum {
            Made::Sum
        } else {
            Made::Other
        }
    }

    /// Where the value that the `return` at `k` gives back is made: before the
    /// `finally` blocks run and the iterators of `for of` are closed.
    fn returned(&self, k: usize) -> Option<usize> {
        let mut k = k;
        while k > 0 {
            let leaves_block = |k: &usize| matches!(self.name(*k), "nip_catch" | "iterator_close_return");
            let closes = |k: &usize| CLOSING.contains(&self.name(*k));
            if let Some(at) = (0..k).rev().take_while(|k| leaves_block(k) || closes(k)).find(leaves_block) {
                k = at;
            } else if matches!(self.name(k - 1), "gosub" | "nip" | "await") {
                k -= 1;
            } else {
                break;
            }
        }
        k.checked_sub(1)
    }

    /// `undefined`, or `void 0`
    fn is_undefined(&self, k: usize) -> bool {
        let i = &self.code.insns[k];
        i.op == Op::Undefined || self.name(k) == "get_var" && self.prog.atoms.text(i.atom) == "undefined"
    }

    fn at(&self, k: usize) -> Step {
        let i = &self.code.insns[k];
        let then = |what: &str| Step::Then(what.into());
        if i.is_cond_jump() {
            let on_true = i.op == Op::IfTrue;
            if let Some(value) = constant(self.code.insns[..k].iter()) {
                return Step::Known(if value == on_true { self.target(k) } else { k + 1 });
            }
            let (what, _) = self.condition(self.tested(k).0);
            let jumps = on_true == self.is_plain(k);
            let (yes, no) = if jumps { (self.target(k), k + 1) } else { (k + 1, self.target(k)) };
            return Step::Test { what, yes, no };
        }
        let before = k.checked_sub(1).map_or(Made::Other, |k| self.value(k));
        match i.op {
            Op::Goto => Step::Known(self.target(k)),
            Op::Call | Op::Apply => then("a call"),
            Op::CallMethod => then("a call of a method"),
            Op::CallConstructor => then("`new`"),
            Op::TailCall => Step::Tail("a call".into()),
            Op::TailCallMethod => Step::Tail("a call of a method".into()),
            Op::Await => then("`await`"),
            Op::Yield => then("`yield`"),
            Op::Throw => Step::End("`throw`".into()),
            Op::ReturnUndef => Step::End(NO_VALUE.into()),
            Op::Return | Op::ReturnAsync => {
                let end = match self.returned(k) {
                    Some(k) if self.is_undefined(k) => NO_VALUE,
                    Some(k) if self.value(k) == Made::Constant => "the end, with a constant",
                    _ => "the end",
                };
                Step::End(end.into())
            }
            _ if i.leaves() || i.op == Op::Ret => Step::End("the end".into()),
            _ => match self.name(k) {
                "put_field" | "put_array_el" | "put_var" => then("a change"),
                "add_loc" | "inc_loc" | "dec_loc" => then("a sum in a variable"),
                "strict_eq" | "strict_neq" | "eq" | "neq" | "lt" | "lte" | "gt" | "gte" if !self.is_tested(k) => {
                    let (what, opposite) = self.condition(Some(k));
                    then(&format!("a value of {}{what}", if opposite { "not " } else { "" }))
                }
                name if STORES.iter().any(|s| name.starts_with(s)) && name != "set_loc_uninitialized" => match before {
                    Made::Constant => then("a constant in a variable"),
                    Made::Sum => then("a sum in a variable"),
                    Made::Other => Step::None,
                },
                _ => Step::None,
            },
        }
    }

    /// Is the value of `k` for a condition?
    fn is_tested(&self, k: usize) -> bool {
        matches!(self.name(k + 1), "if_true" | "if_false" | "if_true8" | "if_false8" | "dup" | "lnot")
    }

    /// The first step from `k` on.  `known`: whether the value on the stack is
    /// true, if a copy of it was tested.  Also where the code goes on after it,
    /// if that is one place.
    fn after(&self, mut k: usize, mut known: Option<bool>) -> (String, Option<usize>) {
        const LONGEST: usize = 2_000;
        for _ in 0..LONGEST {
            let Some(i) = self.code.insns.get(k) else { break };
            if let Some(value) = known {
                match self.name(k) {
                    "lnot" => known = Some(!value),
                    "dup" => {}
                    _ if i.op == Op::Goto => {}
                    _ if i.is_cond_jump() => {
                        // (the value stays if this was a copy too)
                        known = known.filter(|_| self.is_copy(k));
                        k = if value == (i.op == Op::IfTrue) { self.target(k) } else { k + 1 };
                        continue;
                    }
                    _ => known = None,
                }
            }
            match self.at(k) {
                Step::None => k += 1,
                Step::Known(to) => k = to,
                Step::Then(what) => return (what, Some(k + 1)),
                Step::Tail(what) => return (what, Some(self.code.insns.len())),
                Step::End(what) => return (what, None),
                Step::Test { what, .. } => return (what.into(), None),
            }
        }
        ("the end".into(), None)
    }
}
