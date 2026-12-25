//! `--scan`: programs embedded in a memory dump are found at their exact
//! offsets, and structure-like noise is not mistaken for one.

use std::path::PathBuf;

use jarona::bytecode::value::{first_embedded, scan_programs};
use jarona::bytecode::Flavor;

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

/// Deterministic noise (no dependency on `rand`).
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut s = seed;
    (0..len)
        .map(|_| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 56) as u8
        })
        .collect()
}

#[test]
fn finds_embedded_programs() {
    let a = read("tests/fixtures/41_obfuscated.bin");
    let b = read("tests/compat/quickjs-2023.bin");
    let c = read("tests/fixtures/42_minified.bin");
    let mut dump = noise(70_001, 1);
    let mut want = Vec::new();
    for (blob, gap) in [(&a, 4096), (&b, 13), (&c, 0)] {
        want.push((dump.len(), blob.len()));
        dump.extend_from_slice(blob);
        dump.extend(noise(gap, dump.len() as u64));
    }
    dump.extend(noise(9_999, 7));

    let found = scan_programs(&dump, None);
    let got: Vec<(usize, usize)> = found.iter().map(|f| (f.offset, f.program.size)).collect();
    assert_eq!(got, want);
    // the 2023 build is still told apart inside a dump
    assert!(found[1].program.functions().iter().all(|f| f.dialect.is_old()));
    assert!(!found[0].program.functions()[0].dialect.is_old());
}

#[test]
fn validates_candidates_and_prefers_wrapped_programs() {
    // A real-looking atom table and function tag followed by invalid flags/data.
    let mut dump = vec![2, 1, 2, b'x', 14];
    dump.extend([0xff; 32]);
    let raw = dump.len();
    dump.extend(read("tests/compat/quickjs-2019-12-21.bin"));
    assert_eq!(first_embedded(&dump, None).map(|p| p.offset), Some(raw));
    dump.extend_from_slice(b"QBCF");
    dump.extend([0; 8]);
    let wrapped = dump.len();
    dump.extend(read("tests/compat/quickjs-2025-09-13.bin"));
    assert_eq!(first_embedded(&dump, None).map(|p| p.offset), Some(wrapped));
    let found = scan_programs(&dump, None);
    assert_eq!(found.iter().map(|p| p.offset).collect::<Vec<_>>(), [raw, wrapped]);
    assert_eq!(found[0].program.atoms.flavor, Flavor::Vanilla2019);
    assert_eq!(found[1].program.atoms.flavor, Flavor::Vanilla2025_09);
}

#[test]
fn scans_each_compiler_family() {
    for entry in std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compat")).unwrap() {
        let path = entry.unwrap().path();
        if !path.extension().is_some_and(|ext| ext == "bin") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let found = scan_programs(&bytes, None);
        assert_eq!(found.len(), 1, "{path:?}");
        assert_eq!((found[0].offset, found[0].program.size), (0, bytes.len()), "{path:?}");
    }
}

#[test]
fn ignores_noise_and_empty_atom_tables() {
    let mut dump = noise(200_000, 3);
    // version byte, zero atoms, function tag: structurally plausible but
    // never produced by a compiler
    for k in (0..dump.len() - 4).step_by(997) {
        dump[k..k + 3].copy_from_slice(&[0x02, 0x00, 0x0e]);
    }
    assert!(scan_programs(&dump, None).is_empty());
}

/// Bytes that look like a huge atom table from nearly every offset.
#[test]
fn repeated_bytes_take_no_time() {
    let blob = read("tests/fixtures/04_classes.bin");
    for pattern in [&[2u8, 0xff, 0x7f][..], &[2, 0x80, 0x40, 0], &[2, 0x80, 0x80, 0x40, 0, 0, 0, 0]] {
        let mut dump = pattern.repeat(1_000_000 / pattern.len());
        dump.extend(&blob);
        let start = std::time::Instant::now();
        let found = scan_programs(&dump, None);
        assert_eq!(found.iter().map(|f| f.offset).collect::<Vec<_>>(), [dump.len() - blob.len()], "{pattern:x?}");
        assert!(start.elapsed().as_secs() < 30, "{pattern:x?}: {:?}", start.elapsed());
    }
}
