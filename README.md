
![JARONA](developers/pleks/logo.svg)
# JARONA

**A QuickJS byte code disassembler and decompiler, for stock QuickJS and Frida.**

JARONA turns compiled QuickJS scripts back into readable JavaScript that behaves like the original. It is a single Rust program that parses the byte code itself: no QuickJS installation is needed.

- **Any release from 2019-12 to 2026-06**, stock or Frida's fork, detected automatically.
- **Modern JavaScript**: classes with private fields, destructuring, generators, `async`, optional chaining, modules.
- **Scripts that exist only in memory**: recovers agents that are decrypted or downloaded at run time.
- **Checked by round trip**: programs are decompiled, run again and compared with the original.

## Try it in 30 seconds

No build, no clone. Download the binary for your platform from the [releases page](https://github.com/RealThalesGit/JARONA/releases), then:

```bash
# 1. Compile a script with qjsc (or use any .bin you already have)
qjsc -c -o app.c app.js

# 2. Decompile it
jarona-decompile -d app.c

# 3. Verify the round trip against your QuickJS
jarona-decompile --verify /path/to/quickjs app.c -o app.js
```

If that works, you have a working decompiler. If it doesn't, [open an issue](https://github.com/RealThalesGit/JARONA/issues) with the file and the version — that is the fastest way to get a release added.

## Example

`qjsc -c -o app.c app.js`, then `jarona-decompile -d app.c`:

```js
function best(players, { min = 2 } = {}) {
  for (const p of players) {
    if (p.level >= min && p.name?.length) {
      return p;
    }
  }
  return null;
}
class Player {
  constructor(name, level = 1) {
    this.name = name;
    this.level = level;
  }
  #hp = 100;
  hit(damage) {
    this.#hp = Math.max(0, this.#hp - damage);
    return this.#hp || "dead";
  }
}
const p = new Player("Ana", 3);
console.log(best([new Player("Bo"), p])?.name, p.hit(30));
```

This is the actual output. Local names and parameter defaults come back from the byte code; comments and formatting are not stored in it.

## Quick start

Programs for Linux, Windows and Android are on the [releases page](https://github.com/RealThalesGit/JARONA/releases). Those of the latest commit are under "Artifacts" in each run of the [CI](https://github.com/RealThalesGit/JARONA/actions/workflows/ci.yml) (needs a GitHub account).

To build it yourself, with Rust 1.74 or later:

```bash
git clone https://github.com/RealThalesGit/JARONA.git
cd JARONA
cargo build --release --locked
./target/release/jarona-decompile -d script.bin -o script.js
```

| I want to | Command |
|---|---|
| Decompile a script | `jarona-decompile -d script.bin` |
| Compile the result and compare it with the original | `jarona-decompile --verify /path/to/quickjs script.bin -o script.js` |
| Read the disassembly | `jarona-decompile script.bin` |
| See which release compiled it | `jarona-decompile -s script.bin` |
| Find every script in an APK, library or dump | `jarona-decompile --scan -d app.apk` |
| Recover what a script decrypts or evals | `jarona-decompile --runtime -d agent.so` |
| Recover the scripts of a running app (root) | `jarona-decompile --pid com.game -d` |
| Recover scripts from a memory dump | `jarona-decompile --heap -d mem.dump` |


> Warning: `--runtime` **executes** the script. It has no network by default, but on Linux it can read local files. Use a disposable VM for scripts you do not trust. Every other mode only reads the input.

## Help make it cover your release

JARONA supports what people have sent in. If your QuickJS or Frida build is not listed below, or a file fails to decompile, you can help without writing code:

1. **Report the version.** Run `jarona-decompile -s yourfile.bin`. If it prints a warning or the wrong release, open an issue with that output.
2. **Send a sample.** A small compiled script (`.bin` or `.c` from `qjsc`) is enough. If you cannot share the original source, a synthetic one works — the byte code is what matters.
3. **Report a wrong decompilation.** Include the input file, the output, and what it should have been. Round-trip failures are the most useful bugs.
4. **Test a release candidate.** When a new QuickJS or Frida version ships, try it and say what breaks.

Every supported release in the table below exists because someone reported it. The [issues page](https://github.com/RealThalesGit/JARONA/issues) is where that happens.

## Supported releases

| Stock QuickJS | Notes |
|---|---|
| 2019-12-21 to 2020-09-06 | Default builds (no bignum for 2019-12-21) |
| 2020-11-08 to 2023-12-09 | |
| 2024-01-13 | |
| 2025-04-26 | Little-endian only |
| 2025-09-13 to 2026-06-04 | |

| Frida | Its QuickJS fork |
|---|---|
| 14.0 | 2020-09 |
| 14.1 to 16.2.1 | 2020-11 to 2023 |
| 16.2.2 to 17.23 | 2024 |
| 17.24 and later | 2026 |

QuickJS-NG is a different format and is not supported. Neither is Duktape, which Frida used before 14.0; JARONA recognises it and says so. If a file fits no known release, JARONA prints a warning.

## Documentation

- [Command line guide](docs/usage.md): inputs, outputs, every option
- [Recover a script from an Android app](docs/android.md): step by step, on the phone
- [Scripts in memory](docs/memory.md): `--runtime`, `--pid`, `--heap`, `--scan`, Android and device capture
- [How complete the ARM interpreters are](docs/interpreters.md)
- [How it works](docs/internals.md): the decompiler, step by step, and the source tree
- [Testing](docs/testing.md): test suites and round trips

## What it reconstructs

(Full list of language reconstructs)

- **Control flow**: `if`/`else`, `while`, `do`/`while`, `for` (with per-iteration `let` bindings), `for…in`, `for…of`, `for await`, `switch` (including fall-through, `default` in any position, and clauses that all return), labelled statements, `break`/`continue` to outer loops, and `try`/`catch`/`finally` (including optional catch binding, `finally` that returns, and `return`/`break` across `finally`).
- **Expressions**: correct precedence; `&&`, `||` and `??`; `&&=`, `||=` and `??=`; compound assignment; `x++` / `++x`; optional chaining (`a?.b`, `a?.[k]`, `f?.()`, `delete a?.b`); template literals and tagged templates; regular expressions; spread in calls, `new`, arrays and objects; BigInt.
- **Functions**: arrow functions, named function expressions, generators, `yield*`, async functions, async generators, default parameters, rest parameters, destructured parameters, `arguments`, `new.target`.
- **Destructuring**: object and array patterns with defaults, renames, holes, rest elements and nesting, in declarations, assignments, parameters and loop heads.
- **Classes**: `extends`, `super(...)`, `super.x`, getters and setters, static members, computed keys, instance and static fields, private fields and methods (`#x`, `#x in o`), and `static {}` blocks. Default constructors are omitted.
- **Objects**: shorthand properties, methods, accessors, computed keys, `__proto__`, spread, and `super` in object methods.
- **Scripts and modules**: `var`/`let`/`const` and function declarations; imports (default, named and namespace), local exports, re-exports (`export * from`, `export * as ns from`, `export { x as y } from`), `export default`, `import.meta`, dynamic `import()`, and top-level `await`.



Malformed or hostile input is expected: sizes, recursion and work are bounded, and code that cannot be expressed is marked with a comment.

## Limitations

- The output is equivalent JavaScript, not the original text. Comments, formatting and some syntactic choices are lost:
  - `if` chains may be rewritten.
  - Block scopes are flattened. Colliding names are renamed instead.
  - Class fields are listed before methods.
- Constant expressions such as `60 * 60 * 1000` are printed folded.
- Warnings in the output name the function and bytecode offset they come from.
- Local names come from the bytecode. Code compiled without debug information, or by a minifier, keeps its short or synthetic names.
- `var`s that a direct `eval` in a parameter's default declares are reconstructed only approximately.
- Exotic constant-pool values (typed arrays, `SharedArrayBuffer`, BigFloat and BigDecimal from old bignum builds) appear as comments.
- Debug line information is not used for output.

## License

[MIT](LICENSE)

## Contributing

[See CONTRIBUTING.md](CONTRIBUTING.md)