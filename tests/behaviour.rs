//! Behavioural round trip: run the original source and the decompiled
//! output with QuickJS and compare what they print.
//!
//! Needs a QuickJS build: set `QJS_DIR` (directory holding `qjs`) or
//! `QJS_ENGINE` (path of the engine).  Skipped otherwise.

use std::path::{Path, PathBuf};
use std::process::Command;

use jarona::bytecode::value::parse_program;
use jarona::decompiler;

fn engine() -> Option<PathBuf> {
    if let Some(e) = std::env::var_os("QJS_ENGINE") {
        return Some(PathBuf::from(e));
    }
    let d = std::env::var_os("QJS_DIR")?;
    let p = PathBuf::from(d).join("qjs");
    p.exists().then_some(p)
}

fn run(engine: &Path, file: &Path, module: bool) -> String {
    let mut c = Command::new(engine);
    if module {
        c.arg("--module");
    }
    c.arg(file.file_name().unwrap());
    c.current_dir(file.parent().unwrap());
    match c.output() {
        Ok(o) => format!(
            "{}{}exit={}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
            o.status.code().unwrap_or(-1)
        ),
        Err(e) => format!("spawn error: {e}"),
    }
}

#[test]
fn fixtures_behave_the_same() {
    let Some(engine) = engine() else {
        eprintln!("behaviour test skipped: set QJS_DIR or QJS_ENGINE");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tmp = std::env::temp_dir().join(format!("jarona-behaviour-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let mut failures = Vec::new();
    let mut entries: Vec<_> =
        std::fs::read_dir(root.join("tests/fixtures")).unwrap().flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.extension() != Some(std::ffi::OsStr::new("bin")) {
            continue;
        }
        let src = p.with_extension("js");
        if !src.exists() {
            continue;
        }
        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
        let source = std::fs::read_to_string(&src).unwrap_or_default();
        let module = source.lines().any(|l| {
            let t = l.trim_start();
            t.starts_with("import ") || t.starts_with("export ")
        });
        let mut prog = parse_program(&std::fs::read(&p).unwrap(), None).unwrap();
        let dec = decompiler::decompile_program(&mut prog);
        let out = tmp.join(format!("{name}.js"));
        std::fs::write(&out, dec).unwrap();
        // run the original from a copy next to it, so error messages that
        // contain the file name compare equal
        let orig = tmp.join(format!("{name}.orig/{name}.js"));
        std::fs::create_dir_all(orig.parent().unwrap()).unwrap();
        std::fs::copy(&src, &orig).unwrap();
        let a = run(&engine, &orig, module);
        let b = run(&engine, &out, module);
        if a != b {
            failures.push(format!("{name}:\n--- original\n{a}\n--- decompiled\n{b}"));
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
