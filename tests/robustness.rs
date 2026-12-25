//! Malformed input must never crash the tool: every stage (parser,
//! disassembler, decompiler) either succeeds or reports an error.

use std::path::PathBuf;

use jarona::bytecode::value::parse_program;
use jarona::{decompiler, disasm};

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut v: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "bin"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap()))
        .collect();
    v.sort();
    v
}

/// Small deterministic generator (no dependency on `rand`).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Run every stage; panics inside the decompiler are reported as failures.
fn exercise(name: &str, buf: &[u8]) {
    let Ok(mut prog) = parse_program(buf, None) else { return };
    let _ = disasm::disasm_text(&prog);
    let _ = disasm::disasm_json(&prog, name, buf.len(), buf.len());
    let _ = disasm::stats(&prog);
    let _ = disasm::atom_listing(&prog);
    assert!(decompiler::decompile_program_checked(&mut prog).is_some(), "decompiler panicked on {name}");
}

#[test]
fn original_fixtures_decompile() {
    for (name, buf) in fixtures() {
        let mut prog = parse_program(&buf, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        let out = decompiler::decompile_program_checked(&mut prog).unwrap_or_else(|| panic!("{name}: panic"));
        assert!(!out.contains("internal decompiler error"), "{name}");
    }
}

#[test]
fn truncated_inputs() {
    for (name, buf) in fixtures() {
        let step = (buf.len() / 40).max(1);
        let mut n = 0;
        while n < buf.len() {
            exercise(&format!("{name}[..{n}]"), &buf[..n]);
            n += step;
        }
    }
}

#[test]
fn mutated_inputs() {
    let iterations: usize = std::env::var("JARONA_FUZZ_ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(25);
    let mut rng = Lcg(0x5eed_1234);
    for (name, buf) in fixtures() {
        for it in 0..iterations {
            let mut b = buf.clone();
            let edits = 1 + rng.below(4);
            for _ in 0..edits {
                let i = rng.below(b.len());
                match rng.below(4) {
                    0 => b[i] ^= 1 << rng.below(8),
                    1 => b[i] = rng.next() as u8,
                    2 => b[i] = [0x00, 0x7f, 0x80, 0xff][rng.below(4)],
                    _ => {
                        if b.len() > 2 {
                            b.remove(i);
                        }
                    }
                }
            }
            exercise(&format!("{name}#{it}"), &b);
        }
    }
}

#[test]
fn garbage_inputs() {
    let mut rng = Lcg(42);
    for len in [0usize, 1, 2, 3, 8, 64, 1024] {
        for v in [1u8, 2, 0x41, 0x42] {
            let mut b: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            if !b.is_empty() {
                b[0] = v;
            }
            exercise("garbage", &b);
        }
    }
}

/// A function that starts with a conditional jump has nothing on the stack
/// to test, nor an instruction before the jump to look at.
#[test]
fn conditional_jump_as_the_first_instruction() {
    use jarona::bytecode::{tables::Op, value::Value};
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/01_arith.bin")).unwrap();
    let mut prog = parse_program(&bytes, None).unwrap();
    for jump in [Op::IfFalse, Op::IfTrue] {
        let Value::Function(f) = &mut prog.values[0] else { panic!() };
        // jump R; drop; undefined; return; R: return
        f.bytecode =
            vec![jump as u8, 7, 0, 0, 0, Op::Drop as u8, Op::Undefined as u8, Op::Return as u8, Op::Return as u8];
        assert!(decompiler::decompile_program_checked(&mut prog).is_some());
    }
}

/// No release reads these cleanly (atoms that nothing uses, as a modified
/// QuickJS may leave), but the nearest one still does better than any other.
#[test]
fn unclean_files_are_read_as_their_own_release() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compat");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if !path.extension().is_some_and(|x| x == "bin") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let clean = parse_program(&bytes, None).unwrap();
        // the count of atoms fits one byte in the samples
        let mut end = 2;
        for _ in 0..bytes[1] {
            end += 1 + usize::from(bytes[end] >> 1) * if bytes[end] & 1 != 0 { 2 } else { 1 };
        }
        // (seven more: with fewer, the table of another release may fit)
        assert!(bytes[1] < 0x79);
        let mut unclean = bytes.clone();
        unclean[1] += 7;
        unclean.splice(end..end, b"\x02a\x02b\x02c\x02d\x02e\x02f\x02g".iter().copied());
        let got = parse_program(&unclean, None).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        assert!(!got.consistent, "{path:?}");
        assert_eq!(got.atoms.flavor, clean.atoms.flavor, "{path:?}");
        assert_eq!(disasm::disasm_text(&got), disasm::disasm_text(&clean), "{path:?}");
        // cut short: the error is about what is missing
        let e = parse_program(&bytes[..bytes.len() / 2], None).unwrap_err();
        assert!(e.offset > end, "{path:?}: {e}");
    }
}
