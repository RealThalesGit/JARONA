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
        let prog = parse_program(&buf, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        check(&name, &dir.join(format!("{name}.dis")), &disasm::disasm_text(&prog), &mut failures);
        let dec = decompiler::decompile_program_checked(&prog).unwrap_or_else(|| panic!("{name}: decompiler panic"));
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
