//! Byte code to JavaScript decompiler.
//!
//! * `engine`  – symbolic stack, names, values
//! * `exec`    – semantics of the individual instructions
//! * `control` – regions, conditionals, loops, switch, try
//! * `flow`    – order of the instructions: obfuscated or unusual code
//! * `func`    – per-function driver, closures, classes
//! * `passes`  – parameter recovery and clean-ups
//! * `restore` – functions in blocks, tables of constants
//! * `tidy`    – last touches: names, literals
//! * `printer` – JavaScript output

pub mod ast;
pub mod control;
mod dispatch;
pub mod engine;
pub mod exec;
mod flow;
pub mod func;
pub mod names;
pub mod passes;
pub mod printer;
mod rename;
mod restore;
mod stripped;
mod tidy;
mod walk;

use ast::*;
use engine::Role;

use crate::bytecode::value::{Function, Module, Program, Value};

/// Stack size of the decompiler thread: deeply nested code recurses.
const DECOMPILER_STACK: usize = 512 << 20;

/// Decompile every blob of a program.  Functions without debug information
/// get a table of variables in `prog`: disassemble it first.
pub fn decompile_program(prog: &mut Program) -> String {
    decompile_program_checked(prog).unwrap_or_else(|| "/* internal decompiler error */\n".to_string())
}

/// Like [`decompile_program`], but reports an internal failure (a bug in
/// the decompiler) as `None` instead of a placeholder.
pub fn decompile_program_checked(prog: &mut Program) -> Option<String> {
    decompile_values(prog).map(|parts| parts.join("\n"))
}

/// The same, with a text for each of the values of `prog`.
pub fn decompile_values(prog: &mut Program) -> Option<Vec<String>> {
    flow::clean(prog);
    stripped::restore_stripped_slots(prog);
    let prog = &*prog;
    std::thread::scope(|s| {
        match std::thread::Builder::new().stack_size(DECOMPILER_STACK).spawn_scoped(s, || decompile_inner(prog)) {
            Ok(h) => h.join().ok(),
            Err(_) => Some(decompile_inner(prog)),
        }
    })
}

fn decompile_inner(prog: &Program) -> Vec<String> {
    func::allow_attempts();
    let mut parts = Vec::new();
    let n_values = prog.values.len();
    for (k, v) in prog.values.iter().enumerate() {
        let mut out = String::new();
        match v {
            Value::Function(f) => {
                if n_values > 1 {
                    out.push_str(&format!("/* ===== Script {} ===== */\n", k + 1));
                }
                out.push_str(&decompile_script(prog, f));
            }
            Value::Module(m) => {
                if m.name != 0 {
                    out.push_str(&format!("/* ===== Module: {} ===== */\n", prog.atoms.text(m.name)));
                }
                out.push_str(&decompile_module(prog, m));
            }
            other => {
                out.push_str(&format!("/* value */\n({});\n", crate::disasm::format_value(&prog.atoms, other, 0, 2)));
            }
        }
        parts.push(out);
    }
    parts
}

fn warnings_comment(w: &[String]) -> String {
    if w.is_empty() {
        return String::new();
    }
    let mut uniq: Vec<&String> = Vec::new();
    for x in w {
        if !uniq.contains(&x) {
            uniq.push(x);
        }
    }
    let mut s = String::from("/* decompiler warnings:\n");
    for x in uniq.iter().take(20) {
        s.push_str(&format!(" *   {}\n", x.replace("*/", "* /")));
    }
    s.push_str(" */\n");
    s
}

pub fn decompile_script(prog: &Program, f: &Function) -> String {
    let out = func::decompile_function(prog, f, None, Role::Script, 0);
    let mut body = Vec::new();
    if f.js_mode & 1 != 0 {
        body.push(func::use_strict());
    }
    // `var` declarations never initialised in the code
    let mut vars = Vec::new();
    for (name, kind) in &out.globals {
        if *kind == Some(DeclKind::Var) && !out.declared_globals.contains(name) {
            vars.push((Pattern::Target(Box::new(Expr::Id(name.clone()))), None));
        }
    }
    if !vars.is_empty() {
        body.push(Stmt::Decl(DeclKind::Var, vars));
    }
    body.extend(out.def.body);
    tidy::tidy(prog, &mut body);
    let mut s = warnings_comment(&out.warnings);
    s.push_str(&printer::print_program(&body));
    s
}

pub fn decompile_module(prog: &Program, m: &Module) -> String {
    let atoms = &prog.atoms;
    let f = &*m.func;
    let out = func::decompile_function(prog, f, None, Role::Module, 0);
    let source = |i: i32| -> ModuleSource {
        let name = m.req_modules.get(i as usize).map_or_else(|| format!("module{i}"), |a| atoms.text(*a));
        let attribute = |(k, v): &(u32, Value)| match v {
            Value::String(s) => Some((atoms.text(*k), s.clone())),
            _ => None,
        };
        let attributes = m.attributes.get(i as usize).map_or(Vec::new(), |a| a.iter().filter_map(attribute).collect());
        ModuleSource { name, attributes }
    };
    let closure_name =
        |i: i32| -> String { out.closure_names.get(i as usize).cloned().unwrap_or_else(|| format!("_ref{i}")) };
    let mut body: Vec<Stmt> = Vec::new();
    // imports, grouped by module
    let mut used_req = vec![false; m.req_modules.len()];
    let mut groups: Vec<(i32, Vec<ImportSpec>)> = Vec::new();
    for im in &m.imports {
        let local = closure_name(im.var_idx);
        let name = atoms.text(im.import_name);
        let imported = if name == "*" { None } else { Some(name) };
        let spec = ImportSpec { imported, local };
        match groups.iter_mut().find(|(r, _)| *r == im.req_module_idx) {
            Some((_, v)) => v.push(spec),
            None => groups.push((im.req_module_idx, vec![spec])),
        }
        if let Some(u) = used_req.get_mut(im.req_module_idx as usize) {
            *u = true;
        }
    }
    let mut exports: Vec<Stmt> = Vec::new();
    let mut local_exports: Vec<(String, String)> = Vec::new();
    for ex in &m.exports {
        let ename = atoms.text(ex.export_name);
        if ex.export_type == 0 {
            local_exports.push((closure_name(ex.var_idx), ename));
        } else {
            let lname = atoms.text(ex.local_name);
            let from = source(ex.var_idx);
            if let Some(u) = used_req.get_mut(ex.var_idx as usize) {
                *u = true;
            }
            if lname == "*" {
                exports.push(Stmt::ExportAll(Some(ename), from));
            } else {
                exports.push(Stmt::ExportNames(vec![(lname, ename)], Some(from)));
            }
        }
    }
    for &s in &m.star_exports {
        if let Some(u) = used_req.get_mut(s as usize) {
            *u = true;
        }
        exports.push(Stmt::ExportAll(None, source(s)));
    }
    // side-effect imports keep the evaluation order of dependencies
    for (i, used) in used_req.iter().enumerate() {
        if !used {
            body.push(Stmt::Import(source(i as i32), Vec::new()));
        }
    }
    for (r, specs) in groups {
        body.push(Stmt::Import(source(r), specs));
    }
    body.extend(out.def.body);
    // `export default <expression>` is stored in the variable "*default*"
    if let Some(pos) = m.exports.iter().position(|ex| {
        ex.export_type == 0
            && atoms.text(ex.export_name) == "default"
            && f.closure_vars.get(ex.var_idx as usize).is_some_and(|cv| atoms.text(cv.name) == "*default*")
    }) {
        let local = closure_name(m.exports[pos].var_idx);
        let decl = body.iter().position(|s| match s {
            Stmt::Decl(_, ds) => {
                ds.len() == 1
                    && ds[0].1.is_some()
                    && matches!(&ds[0].0, Pattern::Target(t) if matches!(&**t, Expr::Id(n) if *n == local))
            }
            _ => false,
        });
        if let Some(d) = decl {
            if let Stmt::Decl(_, mut ds) = body.remove(d) {
                let mut e = ds.remove(0).1.unwrap();
                match &mut e {
                    Expr::Class(c) if matches!(c.name.as_deref(), Some("default" | "default_")) => c.name = None,
                    Expr::Func(f) if matches!(f.name.as_deref(), Some("default" | "default_")) => f.name = None,
                    _ => {}
                }
                body.insert(d, Stmt::ExportDefault(e));
                local_exports.retain(|(l, x)| !(*l == local && x == "default"));
            }
        }
    }
    if !local_exports.is_empty() {
        body.push(Stmt::ExportNames(local_exports, None));
    }
    body.extend(exports);
    tidy::tidy(prog, &mut body);
    let mut s = warnings_comment(&out.warnings);
    s.push_str(&printer::print_program(&body));
    s
}
