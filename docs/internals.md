# How it works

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
   `for`, and take in the assignments that start them. Expressions used as
   statements, as minifiers write them, become statements (`a && f();` is
   `if (a) { f(); }`). Branches that never run (`if (false)`) are dropped,
   unless there is a function in them. Locals that are used but never declared
   get a declaration. Integer arithmetic on literals is folded
   (`9710 * -1 + 1 * 9117 + 521 * 9` becomes `4096`). Last, `tidy.rs` joins
   split strings (`"to" + "String"`), writes `x["name"]` as `x.name`, `!0` as
   `true` and `0 !== x` as `x !== 0`.
6. **Printing.** The output is valid JavaScript with minimal parentheses.

### Names

- Bindings whose names are not valid identifiers are renamed
  deterministically (`compu-t` becomes `compu_t`).
- String literals and property keys are never renamed.
- Locals that would shadow a global used in the same scope, or have the name
  of another local, get a `$N` suffix. Once the blocks are known, `i$1` goes
  back to `i` where nothing else in its scope is called `i`.
- Scripts compiled without debug information have no names for locals and
  parameters: they become `_v7_0` and `_arg7_0` (function 7). What QuickJS
  names itself (`this`, `new.target`, `arguments`, private `#names`, class
  names) and which variables are `let` or `const` is recovered from the
  instructions.

## Project structure

```text
src/
├── main.rs              CLI
├── lib.rs
├── disasm.rs            text / JSON disassembly, hex dump, statistics
├── process.rs           --pid: finds, pauses and reads a process (Linux, Android)
├── gadget/mod.rs        --arch-interpret: opcodes and strings of a modified gadget
├── gadget/load.rs       the gadget's own loader, interpreted in simulated memory
├── gadget/elf.rs        the gadget's file: segments, pointers, imports
├── gadget/a64.rs        ARM64 interpreter
├── gadget/a32.rs        the same for 32-bit ARM and Thumb
├── gadget/simd.rs       vector operations both share
├── gadget/fp.rs         floating point, for both too
├── gadget/crypto.rs     the AES, SHA, SM3 and SM4 instructions
├── runtime.rs           --runtime: run a script in a sandboxed Frida gadget
├── runtime/early.rs     reads the memory while the script starts (Linux, Android)
├── runtime/win.rs       --runtime on Windows: gadget host, AppContainer
├── xz.rs                .xz (LZMA2) decoder for the downloaded gadgets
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
    ├── flow.rs          order of the instructions: undoes obfuscation, retries
    ├── dispatch.rs      scrambled statements: `switch`, `let`, lists of strings
    ├── func.rs          per-function driver, closures, classes
    ├── passes.rs        parameter recovery and clean-up passes
    ├── stripped.rs      variables of functions without debug information
    ├── rename.rs        renaming of a variable
    ├── restore.rs       functions in blocks, tables of constants
    ├── tidy.rs          last touches: shorter names, plain literals
    ├── walk.rs          mutable walk over the syntax tree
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
├── compat/              byte code of other QuickJS and Frida releases
├── roundtrip.py         round trip of random programs
├── generate_*.py       generators of those programs
├── reduce.py            shrinks a failing program
├── run-heap.sh          --heap against live qjs processes (64/32-bit)
├── run-versions.sh      round trip through several QuickJS releases
└── *.sh                 the shell test runners
tools/
├── gen_tables.py        regenerates src/bytecode/tables.rs
├── frida-dump.js        dumps a process's memory from inside Frida
├── proc-dump.py         dumps a process's memory from outside
├── compare_disasm.py    compares a script with its recompiled output
├── jarona-host.c        32-bit Android host for --runtime
├── jarona-frida.py      attach / run locally, dump and decompile in one step
└── *.h                  vendored QuickJS headers
```

## Opcode and atom tables

`src/bytecode/tables.rs` is generated from the vendored headers in `tools/`.
Do not edit it by hand.

```bash
tools/gen_tables.py           # regenerate
tools/gen_tables.py --check   # verify it is up to date
```
