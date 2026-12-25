//! The command line: what is told about files that are not as they should be,
//! and the exit status.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_jarona-decompile")).args(args).output().unwrap()
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

fn file(name: &str, data: &[u8]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), data).unwrap();
    dir.join(name)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn tells_what_was_not_read() {
    let whole = read("tests/modules/02_reexports/main.bin");
    let modules = |o: &Output| String::from_utf8_lossy(&o.stdout).matches("===== Module: ").count();
    let path = file("whole.bin", &whole);
    let o = run(&["-d", path.to_str().unwrap()]);
    assert!(o.status.success() && modules(&o) == 3 && !stderr(&o).contains("warning"), "{}", stderr(&o));
    // zeros at the end mean nothing
    let path = file("padded.bin", &[&whole[..], &[0; 7]].concat());
    assert!(!stderr(&run(&["-d", path.to_str().unwrap()])).contains("warning"));
    // the last module is cut: the others are printed, but not as if they were all
    let path = file("cut.bin", &whole[..whole.len() - 20]);
    let o = run(&["-d", path.to_str().unwrap()]);
    assert_eq!(modules(&o), 2);
    assert!(stderr(&o).contains("are not byte code that can be read"), "{}", stderr(&o));
}

#[test]
fn names_stay_in_their_comment() {
    // the source file of the script, as long as "01_arith.js"
    let mut data = read("tests/fixtures/01_arith.bin");
    let at = data.windows(11).position(|w| w == b"01_arith.js").unwrap();
    data[at..at + 11].copy_from_slice(b"*/evil();/*");
    let o = run(&["--scan", "-d", file("name.bin", &data).to_str().unwrap()]);
    let first = String::from_utf8_lossy(&o.stdout).lines().next().unwrap().to_string();
    assert!(first.ends_with(" ===== */") && first.matches("*/").count() == 1, "{first}");
}

#[test]
#[cfg(target_os = "linux")]
fn pipes_and_full_disks() {
    let path = file("pipe.bin", &read("tests/fixtures/01_arith.bin"));
    let want = run(&["-d", path.to_str().unwrap()]);
    let mut cat = Command::new("cat").arg(&path).stdout(Stdio::piped()).spawn().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_jarona-decompile"))
        .args(["-d", "/dev/stdin"])
        .stdin(cat.stdout.take().unwrap())
        .output()
        .unwrap();
    cat.wait().unwrap();
    assert!(o.status.success() && o.stdout == want.stdout, "{}", stderr(&o));
    let full = std::fs::File::create("/dev/full").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_jarona-decompile")).arg(&path).stdout(full).output().unwrap();
    assert!(!o.status.success() && stderr(&o).contains("standard output"), "{}", stderr(&o));
}
