//! Golden (snapshot) tests: the disassembly and the decompiled source of
//! every fixture are compared with the files in `tests/golden/`.
//!
//! Regenerate after an intended change with
//!
//!     UPDATE_GOLDEN=1 cargo test --test golden
//!
//! and review the diff.

use std::path::{Path, PathBuf};

use jarona::bytecode::value::parse_program;
use jarona::{decompiler, disasm};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn inputs() -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(root().join("tests/fixtures")).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "bin") {
            v.push((p.file_stem().unwrap().to_string_lossy().into_owned(), p));
        }
    }
    // byte code of other QuickJS releases (not rebuilt by make-fixtures.sh)
    for e in std::fs::read_dir(root().join("tests/compat")).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "bin") {
            v.push((format!("compat_{}", p.file_stem().unwrap().to_string_lossy()), p));
        }
    }
    for e in std::fs::read_dir(root().join("tests/modules")).unwrap().flatten() {
        let p = e.path().join("main.bin");
        if p.exists() {
            v.push((format!("module_{}", e.file_name().to_string_lossy()), p));
        }
    }
    v.sort();
    v
}

fn check(name: &str, path: &Path, actual: &str, failures: &mut Vec<String>) {
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, actual).unwrap();
        return;
    }
    match std::fs::read_to_string(path) {
        Ok(expected) if expected == actual => {}
        Ok(expected) => {
            let line = expected
                .lines()
                .zip(actual.lines())
                .position(|(a, b)| a != b)
                .map_or_else(|| expected.lines().count().min(actual.lines().count()) + 1, |n| n + 1);
            failures.push(format!("{name}: differs from {} (first difference at line {line})", path.display()));
        }
        Err(_) => failures.push(format!("{name}: missing {} (run with UPDATE_GOLDEN=1)", path.display())),
    }
}

#[test]
fn golden_outputs() {
    let dir = root().join("tests/golden");
    let mut failures = Vec::new();
    for (name, path) in inputs() {
        let buf = std::fs::read(&path).unwrap();
        let mut prog = parse_program(&buf, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        check(&name, &dir.join(format!("{name}.dis")), &disasm::disasm_text(&prog), &mut failures);
        let dec =
            decompiler::decompile_program_checked(&mut prog).unwrap_or_else(|| panic!("{name}: decompiler panic"));
        check(&name, &dir.join(format!("{name}.dec.js")), &dec, &mut failures);
    }
    assert!(failures.is_empty(), "golden mismatches:\n  {}", failures.join("\n  "));
}

#[test]
fn quickjs_2023_is_detected() {
    let buf = std::fs::read(root().join("tests/compat/quickjs-2023.bin")).unwrap();
    let prog = parse_program(&buf, None).unwrap();
    assert_eq!(prog.atoms.flavor.name(), "vanilla-2023");
    assert!(prog.functions().iter().all(|f| f.dialect.name() == "vanilla-2023"));
}

#[test]
fn frida_2020_is_detected() {
    use jarona::bytecode::Flavor;
    let bytes = std::fs::read(root().join("tests/compat/frida-14.bin")).unwrap();
    for selection in [None, Some(Flavor::Frida)] {
        let mut p = parse_program(&bytes, selection).unwrap();
        assert_eq!(p.atoms.flavor, Flavor::Frida2020_09);
        let js = decompiler::decompile_program(&mut p);
        // defaults and an `if` in the source compile alike: `length` differs
        for snippet in ["join(a, b = 2, ...rest)", "checked(a, b) {", "(a = 1, b, c = a + 1) =>"] {
            assert!(js.contains(snippet), "missing {snippet} in {js}");
        }
    }
}

/// The compilers of Frida 15.1.17 and 16.0 write the same bytes here.
#[test]
fn frida_15_and_16_are_detected() {
    let bytes = std::fs::read(root().join("tests/compat/frida-15.bin")).unwrap();
    let p = parse_program(&bytes, None).unwrap();
    assert!(p.consistent);
    assert_eq!(p.atoms.flavor, jarona::bytecode::Flavor::OldFrida);
}

/// Reading with the wrong tables must not pass for a clean result.
#[test]
fn mismatched_tables_are_reported() {
    use jarona::bytecode::Flavor;
    let bytes = std::fs::read(root().join("tests/compat/frida-15.bin")).unwrap();
    if let Ok(p) = parse_program(&bytes, Some(Flavor::Vanilla)) {
        assert!(!p.consistent);
    }
    for (name, path) in inputs() {
        let p = parse_program(&std::fs::read(path).unwrap(), None).unwrap();
        assert!(p.consistent, "{name}");
    }
}

/// `qjsc -c` output is read like the bare byte code extracted from it.
#[test]
fn c_source_matches_the_extracted_byte_code() {
    let mut n = 0;
    for (name, path) in inputs() {
        let Ok(source) = std::fs::read(path.with_extension("qjsc")) else { continue };
        let bytes = jarona::bytecode::parse_qjsc_c_source(&source).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(bytes, std::fs::read(&path).unwrap(), "{name}");
        n += 1;
    }
    assert!(n > 40, "{n}");
}

#[test]
fn early_compilers_keep_loop_bindings_and_safe_global_checks() {
    use jarona::bytecode::Flavor;
    for (date, flavor) in [
        ("2019-12-21", Flavor::Vanilla2019),
        ("2020-01-19", Flavor::Vanilla2020_01),
        ("2020-04-12", Flavor::Vanilla2020_04),
        ("2020-07-05", Flavor::Vanilla2020_07),
        ("2020-09-06", Flavor::Vanilla2020_09),
    ] {
        let bytes = std::fs::read(root().join(format!("tests/compat/quickjs-{date}.bin"))).unwrap();
        for selection in [None, Some(Flavor::Vanilla), Some(flavor)] {
            let mut p = parse_program(&bytes, selection).unwrap();
            assert_eq!(p.atoms.flavor, flavor, "{date}");
            let js = decompiler::decompile_program(&mut p);
            for snippet in ["yield* xs", "for (let i =", "typeof missingGlobal"] {
                assert!(js.contains(snippet), "{date}: missing {snippet} in {js}");
            }
        }
    }
}

#[test]
fn unnamed_module_bindings_keep_distinct_slots() {
    use jarona::bytecode::value::Value;
    let bytes = std::fs::read(root().join("tests/modules/01_imports/main.bin")).unwrap();
    let mut prog = parse_program(&bytes, None).unwrap();
    for value in &mut prog.values {
        let Value::Module(m) = value else { continue };
        for cv in &mut m.func.closure_vars {
            cv.name = 0;
        }
    }
    let js = decompiler::decompile_program(&mut prog);
    assert!(!js.contains("_builtin_0"), "{js}");
    let binding = |suffix: &str| js.lines().find_map(|l| l.strip_prefix("const ")?.strip_suffix(suffix)).unwrap();
    let a = binding(" = 1;");
    let b = binding(" = 2;");
    assert_ne!(a, b);
    assert!(js.contains(&format!("return {a} + {b};")), "{js}");
    assert!(js.contains(&format!("export {{ {a} as A, {b} as B,")), "{js}");
}

#[test]
fn unused_function_requires_a_matching_hoisted_binding() {
    use jarona::bytecode::value::Value;
    let bytes = std::fs::read(root().join("tests/fixtures/48_threaded_branches.bin")).unwrap();
    let mut prog = parse_program(&bytes, None).unwrap();
    let js = decompiler::decompile_program(&mut prog);
    assert_eq!(js.matches("function pick()").count(), 2);
    assert!(!js.contains("Unreferenced function"));

    // Removing the earlier name must disable the reconstruction, not
    // introduce a new binding by guessing from the adjacent pool slot.
    let Value::Function(root) = &mut prog.values[0] else { panic!() };
    let parent = root
        .cpool
        .iter_mut()
        .find_map(|v| match v {
            Value::Function(f) if prog.atoms.text(f.name) == "discarded" => Some(f),
            _ => None,
        })
        .unwrap();
    let Value::Function(earlier) = &mut parent.cpool[1] else { panic!() };
    earlier.name = 0;
    let js = decompiler::decompile_program(&mut prog);
    assert!(js.contains("Unreferenced function in constant pool [1]"));
    assert!(js.contains("var pick = function()"));
}

#[test]
fn json_is_valid() {
    for (name, path) in inputs() {
        let buf = std::fs::read(&path).unwrap();
        let prog = parse_program(&buf, None).unwrap();
        let j = disasm::disasm_json(&prog, &name, buf.len(), buf.len());
        let text = serde_json::to_string(&j).unwrap();
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(back.get("blobs").is_some_and(|b| b.is_array()), "{name}");
    }
}
