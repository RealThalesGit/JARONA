//! `--verify`: is the JavaScript that was written the program it came from?
//!
//! The output is compiled with `qjsc`, and the functions of the result are
//! compared with those of the original.  Nothing of the script is run.
//!
//! The same source gives other instructions in another release, and the same
//! program can be written in more than one way.  So a function that is not the
//! same is compared by what it uses: calls, names, values and operators, each
//! with the number of times.  That finds what was lost, added or changed, but
//! not things in another order: for those, `steps` has what follows what.  It is
//! a check, not a proof.

mod steps;

use crate::bytecode::insn::{Code, Insn};
use crate::bytecode::opcodes::Op;
use crate::bytecode::value::{Function, Program, Value};
use crate::bytecode::{parse_qjsc_c_source, value::parse_program};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use steps::steps;

/// What a function uses, and how many times it is written.
type Uses = BTreeMap<String, usize>;

/// A function that does something else once compiled again.
pub struct Difference {
    pub name: String,
    /// What only the original has, or has more of.
    pub lost: Vec<String>,
    /// What only the output has, or has more of.
    pub added: Vec<String>,
}

#[derive(Default)]
pub struct Report {
    pub functions: usize,
    /// With the same instructions and constants.
    pub same: usize,
    /// With other instructions that use the same, in the same order.
    pub alike: usize,
    /// ... once their obfuscation is undone.
    pub cleaned: usize,
    /// Encrypted, so there is nothing to compare.
    pub unreadable: usize,
    pub different: Vec<Difference>,
    /// The two releases of QuickJS are not of the same family.
    pub other_release: bool,
}

impl Report {
    pub fn is_ok(&self) -> bool {
        self.different.is_empty() && self.unreadable == 0
    }

    fn add(&mut self, r: Report) {
        self.functions += r.functions;
        self.same += r.same;
        self.alike += r.alike;
        self.cleaned += r.cleaned;
        self.unreadable += r.unreadable;
        self.different.extend(r.different);
        self.other_release |= r.other_release;
    }
}

/// `path`: the compiler, or the directory that holds it.
pub fn compiler(path: &Path) -> Result<PathBuf, String> {
    let names = ["qjsc", "qjsc.exe"];
    let found = if path.is_dir() { names.iter().map(|n| path.join(n)).find(|p| p.is_file()) } else { None };
    match found {
        Some(p) => std::fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display())),
        None if path.is_file() => std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display())),
        None => Err(format!("--verify {}: no qjsc there (a QuickJS build directory has it)", path.display())),
    }
}

/// Compare `prog`, which was decompiled to `scripts` (one for each of its
/// values), with what `qjsc` makes of them.
pub fn verify(prog: &Program, scripts: &[String], qjsc: &Path) -> Result<Report, String> {
    let mut report = Report::default();
    for (value, script) in prog.values.iter().zip(scripts) {
        if matches!(value, Value::Function(_) | Value::Module(_)) {
            let compiled = compile(prog, value, script, qjsc)?;
            let new = compiled.values.last().ok_or("qjsc wrote no byte code")?;
            report.add(compare(prog, value, &compiled, new));
            report.different.extend(jumps_left(script));
        }
    }
    Ok(report)
}

/// The jumps that the script only has as comments.
fn jumps_left(script: &str) -> Option<Difference> {
    let is_jump = |l: &&str| l.starts_with("/* goto 0x") && l.ends_with(" (unstructured) */");
    let count = script.lines().map(str::trim).filter(is_jump).count();
    (count > 0).then(|| Difference {
        name: "the script".into(),
        lost: vec![format!("{count} jump(s), written as a comment (`goto`)")],
        added: Vec::new(),
    })
}

/// A directory that is removed in the end.
struct Work(PathBuf);

impl Work {
    fn new() -> Result<Work, String> {
        let base = std::env::temp_dir();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = base.join(format!("jarona-verify-{}-{nanos}", std::process::id()));
        // (fails if it exists: it could be someone else's)
        std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Work(dir))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile(prog: &Program, value: &Value, script: &str, qjsc: &Path) -> Result<Program, String> {
    let work = Work::new()?;
    let (source, output) = (work.0.join("script.js"), work.0.join("script.c"));
    std::fs::write(&source, script).map_err(|e| format!("{}: {e}", source.display()))?;
    let mut command = Command::new(qjsc);
    command.current_dir(&work.0).stdin(Stdio::null()).arg("-c");
    if let Value::Module(m) = value {
        command.arg("-m");
        // what it imports is not here: a C module has a name only
        for (k, name) in m.req_modules.iter().enumerate() {
            let name = prog.atoms.text(*name);
            command.arg("-M").arg(format!("{},m{k}", in_script_directory(&name)));
        }
    }
    let done = command.args(["-o", "script.c", "script.js"]).output();
    let done = done.map_err(|e| format!("{}: {e}", qjsc.display()))?;
    if !done.status.success() {
        let text = [done.stderr, done.stdout].concat();
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
        return Err(format!("the output does not compile: {}", lines.join(" ")));
    }
    let c = std::fs::read(&output).map_err(|e| format!("{}: {e}", output.display()))?;
    let bytes = parse_qjsc_c_source(&c).ok_or("qjsc wrote no byte code")?;
    parse_program(&bytes, None).map_err(|e| format!("cannot read what qjsc wrote: {e}"))
}

/// The name `qjsc` gives to a module that `script.js` imports as `name`.
fn in_script_directory(name: &str) -> &str {
    let mut name = name;
    if name.starts_with('.') {
        while let Some(rest) = name.strip_prefix("./") {
            name = rest;
        }
    }
    name
}

/// The functions of `v`, those inside others first.
fn functions(v: &Value) -> Vec<&Function> {
    fn walk<'a>(f: &'a Function, out: &mut Vec<&'a Function>) {
        for v in &f.cpool {
            if let Value::Function(c) = v {
                walk(c, out);
            }
        }
        out.push(f);
    }
    let mut out = Vec::new();
    match v {
        Value::Function(f) => walk(f, &mut out),
        Value::Module(m) => walk(&m.func, &mut out),
        _ => {}
    }
    out
}

fn compare(old_prog: &Program, old: &Value, new_prog: &Program, new: &Value) -> Report {
    let mut report = Report::default();
    let (old, new) = (functions(old), functions(new));
    report.functions = old.len();
    let era = |f: &[&Function]| f.first().map(|f| f.dialect.era());
    report.other_release = era(&old) != era(&new);
    // Each function is compared with one that was not taken yet: their order
    // is not always the same (`var f = function` or a declaration).
    let mut left: Vec<Option<&Function>> = new.into_iter().map(Some).collect();
    let texts: Vec<_> = left.iter().flatten().map(|f| listing(new_prog, f)).collect();
    let mut by_text: HashMap<&[String], Vec<usize>> = HashMap::new();
    for (k, t) in texts.iter().enumerate().rev() {
        by_text.entry(t).or_default().push(k);
    }
    let mut rest = Vec::new();
    for f in old {
        if f.unreadable {
            report.unreadable += 1;
        } else if let Some(k) = by_text.get_mut(&listing(old_prog, f)[..]).and_then(Vec::pop) {
            left[k] = None;
            report.same += 1;
        } else {
            rest.push(f);
        }
    }
    let used: Vec<Uses> = left.iter().map(|f| f.map_or_else(Uses::new, |f| uses(new_prog, f, false))).collect();
    let mut by_uses: HashMap<&Uses, Vec<usize>> = HashMap::new();
    for k in (0..left.len()).rev().filter(|k| left[*k].is_some()) {
        by_uses.entry(&used[k]).or_default().push(k);
    }
    for clean in [false, true] {
        rest.retain(|f| {
            let Some(same) = by_uses.get_mut(&uses(old_prog, f, clean)).filter(|s| !s.is_empty()) else { return true };
            // of the ones that use the same, the one that does it in this order
            const TRIED: usize = 20;
            let code = if clean { Code::of(f, old_prog.big_endian) } else { Code::original(f, old_prog.big_endian) };
            let before = steps(old_prog, &code);
            let after = |k: usize| {
                left[k].map_or_else(BTreeSet::new, |n| steps(new_prog, &Code::original(n, new_prog.big_endian)))
            };
            let found = same.iter().rev().take(TRIED).position(|k| after(*k) == before);
            let k = same.remove(same.len() - 1 - found.unwrap_or(0));
            if found.is_some() {
                report.alike += 1;
                report.cleaned += usize::from(clean);
            } else {
                let after = after(k);
                report.different.push(Difference {
                    name: place(old_prog, f, old_prog.atoms.text(f.name)),
                    lost: before.difference(&after).cloned().collect(),
                    added: after.difference(&before).cloned().collect(),
                });
            }
            left[k] = None;
            false
        });
    }
    // what is left goes with the one that is most like it
    const TRIED: usize = 200;
    for f in rest {
        let name = old_prog.atoms.text(f.name);
        let before = uses(old_prog, f, true);
        let mut best = None;
        for k in (0..left.len()).filter(|k| left[*k].is_some()).take(TRIED) {
            let other = left[k].is_some_and(|n| new_prog.atoms.text(n.name) != name);
            let distance = more(&before, &used[k]).values().chain(more(&used[k], &before).values()).sum::<usize>();
            if best.map_or(true, |b| (other, distance, k) < b) {
                best = Some((other, distance, k));
            }
        }
        let (lost, added) = match best {
            Some((.., k)) => {
                left[k] = None;
                (list(more(&before, &used[k])), list(more(&used[k], &before)))
            }
            None => (vec!["the function".into()], Vec::new()),
        };
        report.different.push(Difference { name: place(old_prog, f, name), lost, added });
    }
    for f in left.into_iter().flatten() {
        let name = place(new_prog, f, new_prog.atoms.text(f.name));
        report.different.push(Difference { name, lost: Vec::new(), added: vec!["the function".into()] });
    }
    report
}

/// The name of a function, and the line it was at if that is known.
fn place(prog: &Program, f: &Function, name: String) -> String {
    let name = if name.is_empty() { "<anonymous>".into() } else { name };
    match f.debug.as_ref().filter(|d| d.line_num > 0) {
        Some(d) => format!("{name} (function #{}, line {} of {})", f.index, d.line_num, prog.atoms.text(d.filename)),
        None => format!("{name} (function #{})", f.index),
    }
}

/// What `a` has more of than `b`.
fn more(a: &Uses, b: &Uses) -> Uses {
    let extra = a.iter().map(|(k, n)| (k.clone(), n.saturating_sub(b.get(k).copied().unwrap_or(0))));
    extra.filter(|e| e.1 > 0).collect()
}

fn list(uses: Uses) -> Vec<String> {
    uses.into_iter().map(|(k, n)| if n > 1 { format!("{k} ({n} times)") } else { k }).collect()
}

/// The instructions of `f` with what they use, but for the numbers that
/// variables, functions and places in the code have.
fn listing(prog: &Program, f: &Function) -> Vec<String> {
    let code = Code::original(f, prog.big_endian);
    let text = |i: &Insn| {
        let name = i.op.info().name;
        if let Some(t) = i.target {
            return format!("{name} {}", code.index_of(t));
        }
        let more = match i.op {
            Op::PushConst => match f.cpool.get(i.arg as usize) {
                Some(Value::Function(_)) | None => String::new(),
                Some(v) => crate::disasm::format_value(&prog.atoms, v, 0, 4),
            },
            Op::PushI32 | Op::Call | Op::TailCall | Op::CallMethod | Op::TailCallMethod | Op::CallConstructor => {
                i.arg.to_string()
            }
            _ if i.atom != 0 => prog.atoms.text(i.atom),
            _ => String::new(),
        };
        format!("{name} {more}")
    };
    code.insns.iter().map(text).collect()
}

/// A thing that a function uses.
#[derive(Clone, PartialEq)]
enum Use {
    Text(String),
    Number(f64),
    Bool(bool),
    Name(String),
    /// `[]`
    Empty,
    Typeof,
    Other(&'static str),
}

impl Use {
    fn show(self) -> Option<String> {
        Some(match self {
            // `a["b"]` or `a.b`
            Use::Text(t) | Use::Name(t) => format!("{t:?}"),
            Use::Number(n) => n.to_string(),
            Use::Bool(b) => b.to_string(),
            Use::Typeof => "`typeof`".into(),
            Use::Other("") | Use::Empty => return None,
            Use::Other(o) => o.into(),
        })
    }
}

/// What the instructions of `f` that can run use.  `clean`: without the
/// obfuscation that the decompiler undid.
fn uses(prog: &Program, f: &Function, clean: bool) -> Uses {
    let code = if clean { Code::of(f, prog.big_endian) } else { Code::original(f, prog.big_endian) };
    let mut found: Vec<Use> = Vec::new();
    let insns = reachable(&code);
    for (k, i) in insns.iter().enumerate() {
        let new = match i.op {
            Op::PushI32 => Use::Number(i.arg.into()),
            Op::PushConst => match f.cpool.get(i.arg as usize) {
                Some(Value::Float64(n)) => Use::Number(*n),
                Some(Value::String(s)) => Use::Text(s.to_string_lossy()),
                Some(Value::Function(_)) | None => Use::Other(""),
                Some(v) => Use::Text(crate::disasm::format_value(&prog.atoms, v, 0, 4)),
            },
            Op::PushAtomValue => Use::Text(prog.atoms.text(i.atom)),
            Op::Typeof => Use::Typeof,
            Op::ArrayFrom if i.arg == 0 => Use::Empty,
            _ => match i.op.info().name {
                "push_empty_string" => Use::Text(String::new()),
                "push_true" => Use::Bool(true),
                "push_false" => Use::Bool(false),
                "get_field" | "get_field2" | "put_field" | "define_field" | "define_method" | "get_var" | "put_var" => {
                    Use::Name(prog.atoms.text(i.atom))
                }
                "get_length" => Use::Name("length".into()),
                // `7 < x` is `x > 7`
                "lt" | "gte" if constant_left(&insns[..k], i.pc) => Use::Other(operator("gt")),
                "gt" | "lte" if constant_left(&insns[..k], i.pc) => Use::Other(operator("lt")),
                name => Use::Other(operator(name)),
            },
        };
        if !simplify(&mut found, &new, i) {
            found.push(new);
        }
    }
    let mut count = Uses::new();
    // directives, and a value that is written in many ways
    let plain = |u: &Use| match u {
        Use::Text(t) => t == "use strict" || t == "use strip",
        Use::Name(n) => n == "undefined",
        _ => false,
    };
    for u in found.into_iter().filter(|u| !plain(u)) {
        if let Some(text) = u.show() {
            *count.entry(text).or_default() += 1;
        }
    }
    count
}

/// Is the first operand of the instruction at `end`, which comes after `code`,
/// a constant?
fn constant_left(code: &[&Insn], end: u32) -> bool {
    const LONGEST: usize = 100;
    let is_constant = |i: &Insn| matches!(i.op, Op::PushI32 | Op::PushConst | Op::PushAtomValue);
    // back to where the second operand starts: how many values are missing
    // before each instruction
    let mut missing = HashMap::from([(end, 1)]);
    let mut wanted = 1;
    for (k, i) in code.iter().enumerate().rev().take(LONGEST) {
        // (`a && b`, `c ? a : b`: nothing goes on after a `goto`)
        if i.op == Op::Goto {
            let Some(n) = i.target.and_then(|t| missing.get(&t)) else { return false };
            wanted = *n;
        }
        let info = i.op.info();
        let more = match i.op {
            Op::Call | Op::CallMethod | Op::CallConstructor | Op::ArrayFrom => i.arg,
            _ => 0,
        };
        wanted += i32::from(info.n_pop) + more - i32::from(info.n_push);
        missing.insert(i.pc, wanted);
        if wanted == 0 {
            let before = &code[k.saturating_sub(LONGEST)..k];
            if !before.iter().any(|j| j.target.is_some_and(|t| t > i.pc && t <= end)) {
                return !is_constant(i) && k > 0 && is_constant(code[k - 1]);
            }
        }
    }
    false
}

/// `a["b"]` is `a.b`, and `1 + 2` is `3`: `new` changes what is before it.
fn simplify(found: &mut Vec<Use>, new: &Use, i: &Insn) -> bool {
    let name = i.op.info().name;
    let n = found.len();
    // `a + "b" + "c"`
    if let ([.., Use::Text(a), Use::Other(PLUS), Use::Text(b)], "add") = (&found[..], name) {
        let text = format!("{a}{b}");
        found.truncate(n - 3);
        found.extend([Use::Text(text), Use::Other(PLUS)]);
        return true;
    }
    // `"function" == typeof x`
    if let (Some(Use::Typeof), Use::Other(EQUAL | SAME)) = (found.last(), new) {
        let from = n.saturating_sub(6);
        if let Some(k) =
            found[from..].iter().rposition(|u| matches!(u, Use::Text(t) if t == "function" || t == "undefined"))
        {
            let is = if found[from + k] == Use::Text("function".into()) { IS_FUNCTION } else { IS_UNDEFINED };
            found.pop();
            found[from + k] = Use::Other(is);
            return true;
        }
    }
    let result = match (&found[n.saturating_sub(2)..], name) {
        ([.., Use::Text(t)], "get_array_el" | "get_array_el2") => (1, Use::Name(t.clone())),
        // `a["b"] += 1`: it is read and written
        ([.., Use::Text(t)], "dup2" | "get_array_el3") => {
            let again = if name == "dup2" { Use::Text(t.clone()) } else { Use::Name(t.clone()) };
            found[n - 1] = Use::Name(t.clone());
            found.push(again);
            return true;
        }
        // `a && 0;`
        ([.., Use::Text(_) | Use::Number(_)], "drop") => (1, Use::Other("")),
        ([.., Use::Text(_) | Use::Number(_)], "to_propkey" | "to_propkey2") => return true,
        ([.., Use::Number(a)], "neg") => (1, Use::Number(-a)),
        ([.., Use::Number(a)], "lnot") => (1, Use::Bool(*a == 0.0)),
        ([.., Use::Empty], "lnot") => (1, Use::Bool(false)),
        ([.., Use::Bool(a)], "lnot") => (1, Use::Bool(!a)),
        // a condition that is known
        ([.., Use::Bool(_) | Use::Number(_)], "if_true" | "if_false") => (1, Use::Other("")),
        ([Use::Number(a), Use::Number(b)], _) => match name {
            "add" => (2, Use::Number(a + b)),
            "sub" => (2, Use::Number(a - b)),
            "mul" => (2, Use::Number(a * b)),
            "shl" => (2, Use::Number(f64::from((*a as i32).wrapping_shl(*b as u32)))),
            _ => return false,
        },
        ([Use::Text(a), Use::Text(b)], "add") => (2, Use::Text(format!("{a}{b}"))),
        // `typeof x == "function"` has an instruction
        ([Use::Typeof, Use::Text(t)], _) if matches!(new, Use::Other(EQUAL | SAME)) => match &t[..] {
            "function" => (2, Use::Other(IS_FUNCTION)),
            "undefined" => (2, Use::Other(IS_UNDEFINED)),
            _ => return false,
        },
        _ => return false,
    };
    found.truncate(n - result.0);
    found.push(result.1);
    true
}

const PLUS: &str = "`+`";
const EQUAL: &str = "`==` or `!=`";
const SAME: &str = "`===` or `!==`";
const IS_FUNCTION: &str = "`typeof` with \"function\"";
const IS_UNDEFINED: &str = "`typeof` with \"undefined\"";

/// How `op` is written, if it matters.
fn operator(op: &str) -> &'static str {
    match op {
        "call" | "tail_call" => "call of a function",
        "call_method" | "tail_call_method" => "call of a method",
        "call_constructor" => "`new`",
        "apply" => "call with `...`",
        "throw" => "`throw`",
        "await" => "`await`",
        "yield" => "`yield`",
        // a condition may be written the other way round
        "lt" | "gte" => "`<` or `>=`",
        "gt" | "lte" => "`>` or `<=`",
        "eq" | "neq" | "is_undefined_or_null" => EQUAL,
        "strict_eq" | "strict_neq" | "is_undefined" | "is_null" => SAME,
        "typeof_is_function" => IS_FUNCTION,
        "typeof_is_undefined" => IS_UNDEFINED,
        "add" | "add_loc" => PLUS,
        "sub" => "`-`",
        "mul" => "`*`",
        "div" => "`/`",
        "mod" => "`%`",
        "pow" => "`**`",
        "and" => "`&`",
        "or" => "`|`",
        "xor" => "`^`",
        "shl" => "`<<`",
        "sar" => "`>>`",
        "shr" => "`>>>`",
        "not" => "`~`",
        "inc" | "inc_loc" | "post_inc" => "`++`",
        "dec" | "dec_loc" | "post_dec" => "`--`",
        "delete" => "`delete`",
        "in" => "`in`",
        "instanceof" => "`instanceof`",
        _ => "",
    }
}

/// The instructions that some path leads to.  Obfuscators add conditions on
/// constants, and what these exclude is not written.
fn reachable(code: &Code) -> Vec<&Insn> {
    let insns = &code.insns;
    let mut seen = vec![false; insns.len()];
    let mut todo = vec![0];
    while let Some(k) = todo.pop() {
        let Some(i) = insns.get(k) else { continue };
        if std::mem::replace(&mut seen[k], true) {
            continue;
        }
        let to = i.target.map(|t| code.index_of(t));
        if i.is_cond_jump() {
            if let Some(value) = constant(insns[..k].iter()) {
                let jumps = value == (i.op == Op::IfTrue);
                todo.push(if jumps { to.unwrap_or(k + 1) } else { k + 1 });
                continue;
            }
        }
        todo.extend(to);
        if i.op != Op::Goto && i.op != Op::Ret && !i.leaves() {
            todo.push(k + 1);
        }
    }
    insns.iter().zip(seen).filter(|(_, s)| *s).map(|(i, _)| i).collect()
}

/// `true`, `!false`, `!![]`: the condition that the code ends with, if it is
/// known.
fn constant<'a>(code: impl DoubleEndedIterator<Item = &'a Insn>) -> Option<bool> {
    let mut code = code.rev();
    let mut not = false;
    loop {
        let i = code.next()?;
        let value = match i.op {
            Op::PushTrue => true,
            Op::PushFalse => false,
            Op::PushI32 => i.arg != 0,
            Op::ArrayFrom if i.arg == 0 => true,
            _ if i.op.info().name == "lnot" => {
                not = !not;
                continue;
            }
            _ => return None,
        };
        return Some(value ^ not);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Program {
        let path = format!("{}/tests/fixtures/{name}.bin", env!("CARGO_MANIFEST_DIR"));
        parse_program(&std::fs::read(path).unwrap(), None).unwrap()
    }

    fn check(old: &Program, new: &Program) -> Report {
        compare(old, &old.values[0], new, &new.values[0])
    }

    /// The functions of a program, to change them.
    fn each(v: &mut Value, change: &mut dyn FnMut(&mut Function)) {
        if let Value::Function(f) = v {
            f.cpool.iter_mut().for_each(|v| each(v, change));
            change(f);
        }
    }

    #[test]
    fn jumps_in_comments_are_found() {
        let script = "while (a) {\n  if (b) {\n    /* goto 0x0016 (unstructured) */\n  }\n}\n";
        assert_eq!(jumps_left(script).map(|d| d.lost), Some(vec!["1 jump(s), written as a comment (`goto`)".into()]));
        assert!(jumps_left("a(); // goto\n").is_none());
    }

    #[test]
    fn a_program_is_the_same_as_itself() {
        for name in ["04_classes", "41_obfuscated", "52_stripped", "63_flattened"] {
            let report = check(&fixture(name), &fixture(name));
            assert!(report.is_ok() && report.same == report.functions && report.functions > 1, "{name}");
        }
    }

    #[test]
    fn changes_are_found() {
        // every function with a different number, one at a time
        let mut changed = 0;
        for name in ["29_operators", "41_obfuscated", "58_finally_continue", "63_flattened"] {
            let old = fixture(name);
            for at in 1..=old.functions().len() {
                let mut new = fixture(name);
                let be = new.big_endian;
                let mut done = false;
                each(&mut new.values[0], &mut |f| {
                    let code = Code::original(f, be);
                    let number = code
                        .insns
                        .iter()
                        .find(|i| f.dialect.info(f.bytecode[i.pc as usize]).name.starts_with("push_i"));
                    if let (true, Some(i)) = (f.index == at, number) {
                        f.bytecode[i.pc as usize + 1] ^= 1;
                        done = true;
                    }
                });
                let report = check(&old, &new);
                assert_eq!(report.is_ok(), !done, "{name}: function {at}");
                assert_eq!(report.different.len(), usize::from(done), "{name}: function {at}");
                changed += usize::from(done);
            }
        }
        assert!(changed > 3);
    }

    /// Jumps on the opposite condition: the same instructions otherwise.
    #[test]
    fn reversed_conditions_are_found() {
        let (mut changed, mut missed) = (0, 0);
        for name in ["16_switch_flow", "42_minified", "55_loop_exits"] {
            let old = fixture(name);
            for at in 1..=old.functions().len() {
                let mut new = fixture(name);
                let be = new.big_endian;
                let mut done = false;
                each(&mut new.values[0], &mut |f| {
                    let code = Code::original(f, be);
                    let raw = |i: &&Insn| f.dialect.info(f.bytecode[i.pc as usize]).name;
                    let compared = code.insns.iter().find(|i| matches!(raw(i), "lt" | "gt" | "strict_eq"));
                    if let (true, Some(i)) = (f.index == at, compared) {
                        let opposite = match raw(&i) {
                            "lt" => "gte",
                            "gt" => "lte",
                            _ => "strict_neq",
                        };
                        let to = (0..=255).find(|op| f.dialect.info(*op).name == opposite).unwrap();
                        f.bytecode[i.pc as usize] = to;
                        done = true;
                    }
                });
                let found = !check(&old, &new).is_ok();
                assert!(done || !found, "{name}: function {at}");
                changed += usize::from(done);
                missed += usize::from(done && !found);
            }
        }
        // (not where both outcomes go on with the same kind of step)
        assert!(changed > 10 && missed * 10 <= changed, "{missed} of {changed}");
    }
}
