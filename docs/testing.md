# Testing

The basic tests need only Rust:

```bash
cargo test                                   # unit, golden and robustness tests
UPDATE_GOLDEN=1 cargo test --test golden     # accept intended output changes
JARONA_FUZZ_ITERS=1000 cargo test --release --test robustness   # longer fuzzing

# Behavioural round trip: needs a QuickJS build (qjs, qjsc)
QJS_DIR=/path/to/quickjs cargo test --test behaviour --test verify
# 7,200 deterministic programs (seeds 0..7199), using the release binary.
# Saves results.json and failing examples under target/roundtrip-*/.
python3 tests/roundtrip.py tests/generate_program.py /path/to/quickjs
# The same in the style of bundled scripts: classes, generators, async,
# destructuring, closures (--strip: without debug information).
python3 tests/roundtrip.py tests/generate_modern.py /path/to/quickjs [--strip]
# Statements in a scrambled order, as obfuscators leave them.
python3 tests/roundtrip.py tests/generate_flattened.py /path/to/quickjs [--strip]
# Every combination of loop, `switch`, `try` or `if` with every jump, and of
# loops without a condition with every way out, in every kind of function.
python3 tests/jumps.py /path/to/quickjs [--strip]
# Every expression with effects in every place it can be used.
python3 tests/effects.py /path/to/quickjs [--strip]
# The tests of the JavaScript standard (github.com/tc39/test262) that QuickJS
# passes, decompiled and run again: 2,000 of them, or --count and --seed.
python3 tests/test262.py /path/to/quickjs /path/to/test262 [--strip]
# --first 100000 --count 5000: other seeds.
# Damage the output of the fixtures at random: how much does --verify find?
# --older BINARY: does it point at what an older version got wrong?
python3 tests/damages.py /path/to/quickjs [--show]
# Shrink a failing example to a few lines.
python3 tests/reduce.py target/roundtrip-xxxx/123/input.js /path/to/quickjs
QJS_DIR=/path/to/quickjs sh tests/run-behaviour.sh   # every fixture
QJS_DIR=/path/to/quickjs sh tests/run-modules.sh     # multi-module projects
QJS_DIR=/path/to/quickjs sh tests/run-sanitize.sh    # binding sanitization
QJS_DIR=/path/to/quickjs sh tests/run-heap.sh        # --heap on live processes
# --heap with another release: compile the fixtures with its own qjsc
QJS_DIR=/path/to/quickjs-2026 HEAP_COMPILE=1 sh tests/run-heap.sh
# compile, decompile and run every fixture with each QuickJS release given
sh tests/run-versions.sh /path/to/quickjs-2024 /path/to/quickjs-2025 ...
# the same without debug information: no names, `let` and `this` recovered
STRIP=1 sh tests/run-versions.sh /path/to/quickjs-2023 ...
sh tests/run-tests.sh                                # every output mode, no crash

# Rebuild the fixtures after editing a tests/fixtures/*.js file
QJS_DIR=/path/to/quickjs sh tests/make-fixtures.sh
```

GitHub runs the main suites on every push (`.github/workflows/ci.yml`) and
builds the programs. The `-debug` packages are slower and larger: they have
debug symbols and overflow checks, for reports of a crash. To publish a release, set the version in `Cargo.toml`
and push the tag of the same version, such as `v7.1.0`.

`generate_program.py` does not cover the whole language: classes, generators,
`async`, destructuring and spread are left to `generate_modern.py` and the
fixtures.

To see that a test finds a bug that was corrected, run it with the program of
before: every script has `--binary`, and `run-*.sh` take `JARONA_BIN`.

## What the round trip checks

The behavioural tests run the original source and the decompiled output with
QuickJS and compare output and exit status, ignoring stack frame positions.
All fixtures, the legacy compatibility script and both module
projects pass, with QuickJS 2024-01-13, 2025-04-26, 2025-09-13 and
2026-06-04 (`run-versions.sh`). `tests/compat/` holds byte code from QuickJS
2019-12-21, several 2020 releases, 2023-12-09, 2025-04-26, 2025-09-13,
2026-06-04, Frida's fork (as used by Frida 14, 15.1.17/16.0 and 17.32.1), which
`make-fixtures.sh` does not rebuild.

Frida's fork before 2024 cannot compile three of these programs, which use
`#x in o`, `static {}` blocks or top-level `await`. They are skipped there.

## Readable and unreadable code

Code read from memory may be encrypted or made for a modified QuickJS. The
tool then prints a comment instead of the function (`is_code` in
`src/bytecode/heap.rs`). Three tests cover both mistakes:

- `ordinary_code_is_readable`: no function of the fixtures (QuickJS 2019 to
  2026, Frida 14 to 17) is taken for unreadable;
- `protected_code_is_unreadable`: at most 1% of the same functions, encrypted
  or with the instructions renumbered, are taken for code;
- `code_of_other_files_is_readable`: the first check on your own `.bin` files:

```sh
JARONA_READABLE=dir1:dir2 cargo test --lib -- --ignored --nocapture other_files
```

`tests/run-heap.sh` also fails when a live function is reported unreadable.

## Comparing a script without running it

`tools/compare_disasm.py` decompiles a script, compiles the result with
`qjsc` and compares both function by function. The script never runs:

```bash
python3 tools/compare_disasm.py --qjsc /path/to/quickjs/qjsc agent.so
```

Differences are not always errors: the same behaviour can compile to
different instructions.
