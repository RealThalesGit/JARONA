# JARONA - QuickJS Bytecode Decompiler

A standalone QuickJS bytecode disassembler and decompiler written in Rust.
It parses QuickJS compiled bytecode directly, without linking against
QuickJS, and rebuilds readable JavaScript that behaves like the original.

Version 7 is a rewrite of the original C implementation, which is kept in
[`legacy/`](legacy) for reference.

## Features

- **Standalone**: no QuickJS runtime dependency; the binary format is parsed
  directly.
- **Input formats**: raw bytecode, `QBCF`-wrapped binaries (`-c` searches a
  whole executable), and the C source written by `qjsc -c` / `qjsc -e`
  (detected automatically).
- **Auto-detection**: endianness, bytecode version, the built-in atom table,
  and the opcode numbering. Supported producers: stock QuickJS 2024-01-13 and
  later, stock QuickJS 2020-11-08 to 2023-12-09 (other opcode set, fewer
  atoms), and Frida's fork of both eras (extra `prepareStackTrace` atom, with
  or without Frida's temporary opcodes; the older Frida builds also leave out
  the three `Atomics` atoms).
- **Output modes**: text disassembly (default), JSON (`-j`), JavaScript (`-d`),
  hex dump (`-x`), statistics (`-s`) and the atom table (`-a`).
- **Decompiler**: rebuilds the source structure:
  - **Control flow**: `if`/`else`, `while`, `do`/`while`, `for` (with
    per-iteration `let` bindings), `for…in`, `for…of`, `for await`, `switch`
    (including fall-through, `default` in any position, and clauses that all
    return), labelled statements, `break`/`continue` to outer loops, and
    `try`/`catch`/`finally` (including optional catch binding, `finally` that
    returns, and `return`/`break` across `finally`).
  - **Expressions**: correct precedence; `&&`, `||` and `??`; `&&=`, `||=` and
    `??=`; compound assignment; `x++` / `++x`; optional chaining (`a?.b`,
    `a?.[k]`, `f?.()`, `delete a?.b`); template literals and tagged templates;
    regular expressions; spread in calls, `new`, arrays and objects; BigInt.
  - **Functions**: arrow functions, named function expressions, generators,
    `yield*`, async functions, async generators, default parameters, rest
    parameters, destructured parameters, `arguments`, `new.target`.
  - **Destructuring**: object and array patterns with defaults, renames, holes,
    rest elements and nesting, in declarations, assignments, parameters and
    loop heads.
  - **Classes**: `extends`, `super(...)`, `super.x`, getters and setters,
    static members, computed keys, instance and static fields, private fields
    and methods (`#x`, `#x in o`), and `static {}` blocks. Default
    constructors are omitted.
  - **Objects**: shorthand properties, methods, accessors, computed keys,
    `__proto__`, spread, and `super` in object methods.
  - **Scripts and modules**: `var`/`let`/`const` and function declarations;
    imports (default, named and namespace), local exports, re-exports
    (`export * from`, `export * as ns from`, `export { x as y } from`),
    `export default`, `import.meta`, dynamic `import()`, and top-level
    `await`.
- **Robustness**: malformed or hostile input never crashes the tool. The
  parser reports typed errors with offsets, all sizes and counts are bounded,
  recursion is depth-limited, and the decompiler has a work budget. When
  something cannot be expressed it says so in a comment.
- **Binding sanitization**: bindings whose names are not valid identifiers
  are renamed deterministically (`compu-t` becomes `compu_t`). String
  literals and property keys are never renamed. Locals that would shadow a
  global used in the same scope get a `$N` suffix.

## Build

```bash
cargo build --release
```

This builds `target/release/jarona-decompile`. It needs a Rust toolchain
(edition 2021). The dependencies are `clap`, `serde`/`serde_json` and
`thiserror`.

## Usage

```text
jarona-decompile [OPTIONS] <INPUT>

  -c, --compiled       Treat input as a compiled binary (search for the QBCF magic / byte code)
  -j, --json           Output JSON-structured data
  -d, --decompile      Output decompiled JavaScript
  -s, --stats          Print statistics to stderr
  -a, --atoms          Print the atom table to stderr
  -x, --hex            Print a hex dump of the byte code payload
      --vanilla        Force the stock QuickJS built-in atom table (any release)
      --frida          Force Frida's built-in atom table (any release)
  -o, --output <FILE>  Write output to a file (default: stdout)
```

Examples:

```bash
jarona-decompile app.bin                  # disassemble
jarona-decompile -d app.bin > app.js      # decompile
jarona-decompile -d app.c > app.js        # straight from `qjsc -c` output
jarona-decompile -c ./program -d          # bytecode embedded in an executable
jarona-decompile -j app.bin > app.json    # JSON for scripts and tools
```

A file compiled from several ES modules holds one blob per module. The
decompiler prints each module after a `/* ===== Module: <name> ===== */`
header. `tests/split_modules.awk` turns that output back into a source tree.

## Project structure

```text
src/
├── main.rs              CLI
├── lib.rs
├── disasm.rs            text / JSON disassembly, hex dump, statistics
├── bytecode/
│   ├── reader.rs        bounds-checked reader (LEB128, endianness)
│   ├── value.rs         parser: atoms, values, functions, modules
│   ├── insn.rs          instruction decoding and normalisation
│   ├── opcodes.rs       dialects (vanilla / Frida), jump targets
│   ├── tables.rs        GENERATED opcode and atom tables
│   ├── jsstring.rs      UTF-16 strings, JavaScript escaping
│   └── numfmt.rs        JavaScript number formatting
└── decompiler/
    ├── engine.rs        symbolic stack, names, values
    ├── exec.rs          semantics of every instruction, stores, patterns
    ├── control.rs       regions, conditionals, loops, switch, try, idioms
    ├── func.rs          per-function driver, closures, classes
    ├── passes.rs        parameter recovery and clean-up passes
    ├── ast.rs           JavaScript syntax tree
    ├── printer.rs       JavaScript printer
    └── names.rs         identifier validation and sanitization
tests/
├── fixtures/            *.js sources, *.qjsc and *.bin compiled with qjsc
├── modules/             multi-module projects
├── golden/              expected disassembly and decompilation
├── golden.rs            snapshot tests
├── robustness.rs        truncated / mutated / random input
├── behaviour.rs         round trip through QuickJS (optional)
└── *.sh                 the shell test runners
tools/
├── gen_tables.py        regenerates src/bytecode/tables.rs
└── *.h, *.txt           vendored QuickJS headers / Frida opcode list
legacy/                  the previous C implementation
```

### Opcode and atom tables

`src/bytecode/tables.rs` is generated from the vendored headers in `tools/`.
Do not edit it by hand.

```bash
tools/gen_tables.py           # regenerate
tools/gen_tables.py --check   # verify it is up to date
```

## How it works

1. **Parsing.** The header gives the version and endianness. The atom table,
   then the tagged values (functions, modules, constants) are read with
   strict bounds and depth limits. The atom table and the opcode numbering
   are detected per file: every user atom is referenced at least once, so
   only the right combination makes the atom references (in the metadata and
   in the instructions) line up exactly with the file's atom table.
2. **Decoding.** Instructions are decoded and normalised: short forms such as
   `push_1`, `get_loc0` and `if_false8` become their general form, and Frida's
   opcode numbering is mapped to stock numbering.
3. **Symbolic execution.** Each function runs over a symbolic operand stack
   whose entries are expressions. Copies made by `dup` share an identity,
   which recognises the result of `&&`/`||`/`??`, assignments used as values,
   and `x++`.
4. **Structuring.** Regions of code become statements. Loops are found from
   their back edges. Conditionals are merged into `&&`/`||` chains and
   ternaries. Switch clauses, try/catch/finally and compiler idioms
   (destructuring, `yield*`, class field initialisers, iterator closing) are
   matched directly, as are the shapes that obfuscators and QuickJS's jump
   threading leave behind (flattened `while`/`switch` dispatchers, catch
   handlers placed after a loop's back jump, jumps straight to a `return`).
5. **Clean-up.** Parameter defaults, rest parameters and patterns are
   recovered from the function prologue. `while` loops with an update become
   `for`. Locals that are used but never declared get a declaration.
   Integer arithmetic on literals is folded (`9710 * -1 + 1 * 9117 + 521 * 9`
   becomes `4096`).
6. **Printing.** The output is valid JavaScript with minimal parentheses.

## Testing

```bash
cargo test                                   # unit, golden and robustness tests
UPDATE_GOLDEN=1 cargo test --test golden     # accept intended output changes
JARONA_FUZZ_ITERS=1000 cargo test --release --test robustness   # longer fuzzing

# Behavioural round trip: needs a QuickJS build (qjs, qjsc)
QJS_DIR=/path/to/quickjs cargo test --test behaviour
QJS_DIR=/path/to/quickjs sh tests/run-behaviour.sh   # every fixture
QJS_DIR=/path/to/quickjs sh tests/run-modules.sh     # multi-module projects
QJS_DIR=/path/to/quickjs sh tests/run-sanitize.sh    # binding sanitization
sh tests/run-tests.sh                                # every output mode, no crash

# Rebuild the fixtures after editing a tests/fixtures/*.js file
QJS_DIR=/path/to/quickjs sh tests/make-fixtures.sh
```

The behavioural tests run the original source and the decompiled output with
QuickJS and require identical output. All 40 fixtures and both module
projects pass. `tests/compat/` holds byte code from QuickJS 2023-12-09, which
`make-fixtures.sh` does not rebuild.

## Limitations

- The output is equivalent JavaScript, not the original text. Comments,
  formatting and some syntactic choices are lost:
  - `if` chains may be rewritten.
  - Block scopes are flattened. Colliding names are renamed instead.
  - Class fields are listed before methods.
- Constant expressions such as `60 * 60 * 1000` are printed folded.
- Warnings in the output name the function and bytecode offset they come
  from.
- Local names come from the bytecode. Code compiled without debug
  information, or by a minifier, keeps its short or synthetic names.
- `with` statements and direct `eval` scope tricks are reconstructed only
  approximately.
- Exotic constant-pool values (typed arrays, `SharedArrayBuffer`, BigFloat
  and BigDecimal from old bignum builds) appear as comments.
- Debug line information is not used for output.
