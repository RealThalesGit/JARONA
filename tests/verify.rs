//! `--verify` with a real compiler (`QJS_DIR`; without it: skipped).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn verify(qjs: &Path, input: &str) -> Output {
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(input);
    let mut command = Command::new(env!("CARGO_BIN_EXE_jarona-decompile"));
    command.arg("--verify").arg(qjs).arg(input).output().unwrap()
}

fn qjs_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("QJS_DIR").map(PathBuf::from);
    if dir.is_none() {
        eprintln!("skipped: QJS_DIR is not set");
    }
    dir
}

#[test]
fn no_compiler() {
    let out = verify(Path::new("no-such-directory"), "04_classes.bin");
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no qjsc there"));
}

#[test]
fn good_output() {
    let Some(dir) = qjs_dir() else { return };
    for name in [
        "04_classes.bin",
        "41_obfuscated.bin",
        "52_stripped.bin",
        "58_finally_continue.bin",
        "63_flattened.bin",
        // `"s" >= (i && v)` is written the other way round
        "75_loop_bindings.bin",
        "78_return_from_loop.bin",
    ] {
        let out = verify(&dir, name);
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}: {text}");
        assert!(!out.stdout.is_empty() && text.contains("with the same instructions"), "{name}");
    }
}

/// A compiler that changes the script first: the output is wrong.
#[cfg(unix)]
#[test]
fn bad_output() {
    use std::os::unix::fs::PermissionsExt;
    let Some(dir) = qjs_dir() else { return };
    let real = std::fs::canonicalize(dir.join("qjsc")).unwrap();
    let work = std::env::temp_dir().join(format!("jarona-bad-output-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let fake = work.join("qjsc");
    for (name, change, expected) in [
        ("04_classes.bin", "s/return/throw/", "`throw`"),
        ("04_classes.bin", "s/return/return (/", "does not compile"),
        // out of `try ... finally` and `for ... of`
        ("78_return_from_loop.bin", "s/return [cr];/return;/", "without a value"),
        ("75_loop_bindings.bin", "s/ <= \"s\"/ > \"s\"/", "`>` is"),
        ("75_loop_bindings.bin", "s/ <= \"s\"/ >= \"s\"/", "`<`"),
    ] {
        let script = format!(
            "#!/bin/sh\nsed '{change}' script.js > new.js && mv new.js script.js\nexec '{}' \"$@\"\n",
            real.display()
        );
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = verify(&work, name);
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && text.contains(expected), "{name}: {change}: {text}");
    }
    std::fs::remove_dir_all(&work).unwrap();
}

/// What a module imports is not at hand.
#[test]
fn modules() {
    let Some(dir) = qjs_dir() else { return };
    for name in ["01_imports", "02_reexports", "03_scrambled"] {
        let out = verify(&dir, &format!("../modules/{name}/main.bin"));
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    }
}
