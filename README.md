# JARONA - QuickJS Bytecode Decompiler

A standalone QuickJS bytecode disassembler and decompiler written in Rust.
It parses QuickJS compiled bytecode directly, without linking against
QuickJS, and rebuilds readable JavaScript that behaves like the original.

Version 7 is a rewrite of the original C implementation, which is kept on
the [`legacy`](../../tree/legacy) branch for reference.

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
- **Memory dumps**: `--heap` rebuilds the scripts that a running Frida or
  QuickJS runtime holds as live objects. `--scan` finds serialised byte code
  in a dump, APK or library, and `--extract` saves each blob.
  `tools/frida-dump.js` (inside Frida or a gadget) and `tools/proc-dump.py`
  (from outside) write the dump.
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
      --scan           Search the whole input (a memory dump, an APK, a library)
                       for every embedded program
      --extract <DIR>  With --scan: also write each program found to
                       DIR/<offset>.bin
      --heap           Rebuild the scripts a running Frida holds from a memory
                       dump (INPUT plus INPUT.map, or --map FILE)
      --runtime        Run the script in the Frida runtime of its release
                       (Linux, no root, no network) and decompile its memory
      --wait <SECONDS> With --runtime: how long the script runs (default 5)
      --allow-network  With --runtime: let the script reach the network
      --gadget <RELEASE|FILE>
                       With --runtime: the Frida release (or gadget library)
                       to use instead of the one matching the script
  -o, --output <FILE>  Write output to a file (default: stdout)
```

Examples:

```bash
jarona-decompile app.bin                  # disassemble
jarona-decompile -d app.bin > app.js      # decompile
jarona-decompile -d app.c > app.js        # straight from `qjsc -c` output
jarona-decompile -c ./program -d          # bytecode embedded in an executable
jarona-decompile -j app.bin > app.json    # JSON for scripts and tools
jarona-decompile --scan -d mem.dump       # every program in a memory dump
jarona-decompile --runtime -d agent.so    # run it, decompile what it decrypts or evals
```

### Scripts that exist only in memory

Some Frida agents are never stored as plain byte code: they are decrypted
or downloaded at run time. Once the runtime has loaded a script, the
serialised byte code is freed and only live QuickJS objects remain.
`--heap` rebuilds the scripts from those objects (`JSFunctionBytecode`,
the runtime's atom table, the constant pools).

On a PC no device is needed: `--runtime` runs the script in a real Frida
runtime and decompiles what is left in its memory, payloads included:

```bash
jarona-decompile --runtime -d libscript.so -o out.js
jarona-decompile --runtime --wait 20 -d agent.js       # source works too
jarona-decompile --runtime --gadget 17.20.0 -d agent.js
```

- The Frida gadget of the script's release is downloaded once from
  github.com/frida into `~/.cache/jarona`: 16.1.11 for QuickJS 2023 byte
  code, 16.7.19 for QuickJS 2024 byte code and for source. `--gadget`
  picks another release (anything up to 17.23) or a local gadget file.
- It needs no root: the script runs in its own user and network namespace
  (`unshare -rn`), so it has **no network**. Loaders download and `eval`
  their payload, so pass `--allow-network` only when you mean to let one
  reach its server.
- What the script prints is shown as `[script]` lines.
- Linux only: x86_64, x86, arm64 or armhf. Frida 17.24 and later
  (QuickJS 2025, byte code version 5) runs, but its memory cannot be
  decompiled yet.
- On a PC the game is not there (no Java, no game library), so scripts
  that wait for it keep less code alive than on a phone. Use
  `tools/jarona-frida.py` on a device for those.

`tools/jarona-frida.py` does the same against a device, in one command:

```bash
# a device with frida-server (pip install frida): attach, pull the memory
# over Frida's channel, decompile
tools/jarona-frida.py -U -n Game
tools/jarona-frida.py -U -f com.example.game --wait 20    # spawn, let it run
tools/jarona-frida.py -U -n Game --load agent.so          # load a script first

# no device: run the script here in the Frida gadget of the matching release
# (downloaded once from github.com/frida), without network access
tools/jarona-frida.py --local libscript.so
```

The results land in `jarona-out/<target>-<time>/`:

- `heap.js`: the live functions.
- `scan.js`: serialised byte code still in memory.
- `loaded.js`: the file given to `--load`/`--local`, decompiled directly.
- `log.txt` and `console.txt`: what was found and what the script printed.

`--local` isolates the script with `unshare -rn`, because loaders download
and `eval` their payload. Pass `--allow-network` only when you mean to let
it reach its server.

By hand:

1. Dump the process. Use `tools/frida-dump.js` next to the script (as a
   Frida CLI script, or in a gadget `script-directory`: its header shows
   both), or use `tools/proc-dump.py` from outside the process (Linux, or
   Android with root). The second is needed when the script keeps Frida's
   JavaScript thread busy. Either writes `mem.dump` and `mem.dump.map`
   (the address of every range).
2. Rebuild the scripts:

   ```bash
   jarona-decompile --heap -d mem.dump > recovered.js
   jarona-decompile --heap mem.dump              # disassembly
   ```

Each runtime is found from its functions. Its atom table tells the QuickJS
release and Frida's extra atom. The opcode numbering is the one under
which every operand of every function is in bounds. Frida's own runtime
scripts and `frida-dump.js` are skipped unless `--all` is given. Supported:
Frida 16 (QuickJS 2023 and 2024 releases) and stock QuickJS of the same
releases, 32-bit and 64-bit, little-endian. Android's tagged heap pointers
are handled.

Only what is still alive can be recovered. Once a script has run, its
top-level code is freed, together with nested functions that never became
closures. Functions kept by hooks, callbacks and exports survive. They are
printed as `name_<address> = function (…) {…}`, with byte code identical to
the original. Classes are not rebuilt (their methods are printed one by
one). Tagged template objects and big integers in a constant pool become
`undefined`, with a warning.

`--scan` looks for serialised byte code instead. It finds scripts embedded in APKs and libraries, or a copy that is still in
memory. It checks a cheap structural prefilter first and then does a full
parse, which must be consistent: the atom references must match the table
exactly. Random bytes and partial copies are therefore rejected, and a
150 MB dump is scanned in about 10 seconds. `--extract DIR` saves each
program found.

A file compiled from several ES modules holds one blob per module. The
decompiler prints each module after a `/* ===== Module: <name> ===== */`
header. `tests/split_modules.awk` turns that output back into a source tree.

## Project structure

```text
src/
├── main.rs              CLI
├── lib.rs
├── disasm.rs            text / JSON disassembly, hex dump, statistics
├── runtime.rs           --runtime: run a script in a sandboxed Frida gadget
├── bytecode/
│   ├── reader.rs        bounds-checked reader (LEB128, endianness)
│   ├── value.rs         parser: atoms, values, functions, modules
│   ├── heap.rs          live functions recovered from a memory image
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
├── scan.rs              programs found inside a memory dump
├── run-heap.sh          --heap against live qjs processes (64/32-bit)
└── *.sh                 the shell test runners
tools/
├── gen_tables.py        regenerates src/bytecode/tables.rs
├── frida-dump.js        dumps a process's memory from inside Frida
├── proc-dump.py         dumps a process's memory from outside
├── jarona-frida.py      attach / run locally, dump and decompile in one step
└── *.h, *.txt           vendored QuickJS headers / Frida opcode list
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
   handlers placed after a loop's back jump, jumps straight to a `return`),
   and those of minified bundles (`a || b && c` tested directly by a jump,
   loop and `else` exits threaded to the end of the enclosing branch).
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
QJS_DIR=/path/to/quickjs sh tests/run-heap.sh        # --heap on live processes
sh tests/run-tests.sh                                # every output mode, no crash

# Rebuild the fixtures after editing a tests/fixtures/*.js file
QJS_DIR=/path/to/quickjs sh tests/make-fixtures.sh
```

The behavioural tests run the original source and the decompiled output with
QuickJS and require identical output. All 41 fixtures and both module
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
