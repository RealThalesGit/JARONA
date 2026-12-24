# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

JARONA is a standalone QuickJS bytecode disassembler and decompiler (stock QuickJS 2019-12 to 2026-06 and Frida's fork). The binary is `jarona-decompile`; the library crate is `jarona`. Minimum Rust is 1.74.

## Commands

```bash
cargo build --release --locked      # the shell and Python test runners use target/release/jarona-decompile

# What the CI lint job checks
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
python3 tools/gen_tables.py --check

cargo test --locked                                    # needs only Rust
cargo test --locked --test golden golden_outputs       # a single test (suites: golden, robustness, scan, behaviour, verify)
cargo test --locked --lib leb128                       # unit tests by name
UPDATE_GOLDEN=1 cargo test --test golden               # accept intended output changes, then review the diff

# Try one fixture
target/release/jarona-decompile -d tests/fixtures/04_classes.bin   # JavaScript (without -d: disassembly)
```

Tests that run JavaScript need a QuickJS build directory holding `qjs` and `qjsc` (CI uses 2024-01-13). Shell runners need a release build first, or `JARONA_BIN`:

```bash
QJS_DIR=/path/to/quickjs cargo test --test behaviour   # silently passes as "skipped" without QJS_DIR
sh tests/run-tests.sh                                  # every output mode, no QuickJS needed
QJS_DIR=/path/to/quickjs sh tests/run-modules.sh       # also run-sanitize.sh, run-heap.sh
sh tests/run-versions.sh /path/to/quickjs-A /path/to/quickjs-B     # several releases; STRIP=1 for no debug info
python3 tests/roundtrip.py tests/generate_modern.py /path/to/quickjs [--strip]   # random programs
python3 tests/jumps.py /path/to/quickjs [--strip]      # every loop/switch/try with every jump
python3 tests/effects.py /path/to/quickjs [--strip]    # every expression with effects in every place
python3 tests/test262.py /path/to/quickjs /path/to/test262 [--strip]   # tests of the JavaScript standard
python3 tests/reduce.py target/roundtrip-xxxx/123/input.js /path/to/quickjs      # shrink a failure
```

See `docs/testing.md` for the rest.

## Architecture

The flow is bytes → `Program` → text. `bytecode::value::parse_program` builds a `Program` (atoms, functions, modules, constants), which goes to `disasm` or `decompiler::decompile_program`.

**Releases (`src/bytecode/`).** Three related notions span `value.rs` and `opcodes.rs`:
- `Era`: a release family, with its serialisation format and opcode set.
- `Flavor`: the built-in atom set (this fixes where user atoms start).
- `Dialect`: the opcode numbering of a function's code.

They are detected per file by checking that atom references line up with the atom table, not by trusting the version byte, which several releases share. `insn.rs` then normalises short opcodes and Frida's numbering into the common `Op`, so the decompiler mostly works on one instruction set. Supporting a release means a vendored header in `tools/`, `gen_tables.py`, these enums and a sample in `tests/compat/`.

**Decompiler (`src/decompiler/`).** One `Eng` (defined in `engine.rs`) handles one function; its `impl` is spread over several files:
- `engine.rs`: symbolic stack, names and values. A stack entry (`SVal`) has an identity shared by the copies `dup` makes; `&&`/`||`/`??`, assignments used as values and `x++` are recognised through it.
- `exec.rs`: what each instruction does (`step`), variable stores, destructuring patterns.
- `control.rs`: turns instruction ranges into statements (`region`): conditionals, loops, `switch`, `try`, and compiler idioms (`idiom`).
- `flow.rs`: the order of the instructions. `clean` undoes obfuscation (constants in sums, false conditions, flattening) in programs that show signs of it, for every release; when a function comes out with unstructured jumps or warnings (`Eng::trouble`), `func.rs` tries the equivalent `other_orders` and keeps the best. Jumps still left become `break`s out of labeled blocks (`Eng::blocks`), and `left_out` counts what a changed order would lose.
- `dispatch.rs`: turns the other forms of flattening (`let`, `switch (state)`, `"2|0|1".split("|")`) into the one `flow.rs` follows. It changes nothing unless the whole order is found. When a function does not work out with all of them undone, `flow::order_some` undoes them one by one and leaves the ones that fail.
- `func.rs`: drives a function, its closures and classes.
- `passes.rs`: clean-up on the finished syntax tree (`ast.rs`), such as parameters and `for` loops. `for (let ...)` with functions made in it has a new binding for each round (`Eng::renewed`), which QuickJS does not make after a `continue`: `renewed_loops` and `end_rounds` keep both as they were.
- `restore.rs`: on the whole script: functions declared in blocks (the compiler makes them twice) and tables of constants (`t[3]` becomes the value).
- `tidy.rs`: last touches on the whole script (`i$1` back to `i`, split strings), before `printer.rs`.
- `stripped.rs`: rebuilds the variable table of functions without debug information. It modifies the `Program`, so disassemble before decompiling if you need both.

**Checking (`src/verify.rs`).** `--verify` compiles the output with `qjsc` and compares the functions by instructions, then by what they use (`uses`: calls, names, values, operators) and by what follows what (`verify/steps.rs`). When the decompiler learns a new way to write the same thing, `simplify` there may have to know it too.

**Scripts in memory.** `process.rs` (`--pid`), `runtime.rs` (`--runtime`, which **executes** the script in a Frida gadget) and memory dumps (`--heap`) all produce a `heap::Image`. `bytecode/heap.rs` finds the QuickJS runtimes in it and rebuilds `Program`s for the same decompiler. `gadget/` (`--gadget FILE --arch-interpret`) reads a modified ARM gadget (64 or 32 bits) without running it, to undo renumbered opcodes and encrypted strings before the normal parsing. When that is not enough, `gadget/load.rs` interprets the gadget's own `JS_ReadObject` in simulated memory, which gives another `heap::Image` (`docs/interpreters.md` says how complete this is). `--scan` is separate: it looks for serialised bytecode in any file.

## Things to know

- `src/bytecode/tables.rs` is generated: change `tools/gen_tables.py` or the headers in `tools/`, then run the script.
- The output must behave like the original program, not just look right. Golden files only show that output changed; use the round-trip tests to show that it is correct.
- Input is untrusted: keep reads bounds-checked and recursion and work limited. Code that cannot be expressed becomes a comment or warning, not a panic (`tests/robustness.rs`).
- After editing `tests/fixtures/*.js`, run `QJS_DIR=... sh tests/make-fixtures.sh` and update the golden files. It does not rebuild `tests/compat/*.bin`, which come from other releases.
- `process.rs` is compiled only for Linux and Android, and `runtime/win.rs` is for Windows. CI also builds Linux arm64, Windows and Android (arm64, arm32, x86_64).
- To release, set the version in `Cargo.toml` (and `Cargo.lock`) and push the matching tag, such as `v7.1.1`. CI publishes it.
