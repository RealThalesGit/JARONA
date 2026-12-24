# Command line guide

```text
jarona-decompile [OPTIONS] <INPUT>
```

The default output is a text disassembly on stdout. Statistics, the atom
table and warnings go to stderr, so redirecting the output is safe.

## Input

These are recognised without any option:

- raw byte code, as written by `JS_WriteObject`;
- `QBCF`-wrapped byte code;
- the C source written by `qjsc -c` or `qjsc -e`.

| Option | Use it for |
|---|---|
| `-c`, `--compiled` | One program embedded in an executable or library |
| `--scan` | Every program in a memory dump, APK or library |
| `--extract <DIR>` | With `--scan`: also save each program as `DIR/<offset>.bin` |
| `--heap` | Scripts held as live objects in a memory dump |
| `--pid <PID\|NAME>` | Scripts held by a running process (Linux, Android) |
| `--save-dump <FILE>` | With `--pid` or `--runtime`: also keep the memory read, for `--heap` |
| `--map <FILE>` | With `--heap`: the list of ranges (default: `INPUT.map`) |
| `--all` | With `--heap` or `--pid`: also print Frida's own runtime scripts |
| `--runtime` | Run a script in a Frida gadget and decompile its memory |

`--scan`, `--heap`, `--pid` and `--runtime` are explained in
[Scripts in memory](memory.md).

## Output

| Option | Result |
|---|---|
| *(none)* | Text disassembly |
| `-d`, `--decompile` | JavaScript |
| `--verify <QUICKJS>` | JavaScript, and on stderr how it compares with the original (see [below](#checking-the-output)) |
| `-j`, `--json` | Disassembly as JSON |
| `-x`, `--hex` | Hex dump of the byte code |
| `-s`, `--stats` | Statistics on stderr, including the detected release |
| `-a`, `--atoms` | Atom table on stderr |
| `-o`, `--output <FILE>` | Write to a file instead of stdout |

## Checking the output

`--verify` compiles the decompiled script with the `qjsc` of a QuickJS build
directory and compares its functions with those of the original. The script
is never run.

```bash
jarona-decompile --verify /path/to/quickjs app.bin -o app.js
```

```text
info: --verify: 6 function(s): 3 with the same instructions, 2 with others that do the same
warning: --verify: update (function #5, line 18 of app.js)
    only in the original: 10
    only in the output: 11
error: --verify: 1 function(s) to look at: a difference may be an error, or the same thing in other words
```

- *The same instructions*: the function compiles to the same code.
- *Others that do the same*: the same calls, names, values and operators, the
  same number of times, and the same steps after each step and each outcome of
  a condition, in code that is not identical. Another release of QuickJS does
  this, as does undoing obfuscation.
- Every other function is listed with what differs. The exit status is then 1,
  as it is when the output does not compile.

It is a check, not a proof: it finds most errors, but does not see one variable
used in place of another, nor some conditions that are reversed or `break`s that are missing between
similar statements. A difference is not always an error: the decompiler
writes `a || (a = {})` as `a ||= {}` and leaves out code that cannot run.

Best is the release the script was compiled with (`-s` shows it), as more
instructions are then the same. It does not work with `--scan`, `--heap`,
`--pid` and `--runtime`.

## Options of `--runtime`

| Option | Meaning |
|---|---|
| `--wait <SECONDS>` | How long the script runs (default: 5) |
| `--allow-network` | Let the script reach the network |
| `--gadget <RELEASE\|FILE>` | Frida release, or a local gadget library |
| `--gadget-release <VERSION>` | With `--gadget <FILE>`: the release of Frida the gadget was made from, if it hides it |
| `--gadget-config <NAME>` | With `--gadget <FILE>`: the configuration file a modified gadget looks for |
| `--runtime-host <FILE>` | Linux and Android: host executable for the gadget |

## Modified gadgets

| Option | Meaning |
|---|---|
| `--gadget <FILE> --arch-interpret [arm64\|arm32]` | Read a script only this gadget can load, by interpreting the gadget's code. Nothing is run, and any computer will do. Without a value, the processor is taken from the gadget |

See [scripts only a modified gadget can load](memory.md#scripts-only-a-modified-gadget-can-load).

## Examples

```bash
jarona-decompile app.bin                      # disassemble
jarona-decompile -d app.bin -o app.js         # decompile
jarona-decompile -d app.c > app.js            # straight from `qjsc -c` output
jarona-decompile -c ./program -d              # embedded in an executable
jarona-decompile -j app.bin > app.json        # for scripts and other tools
jarona-decompile --scan --extract out app.apk # every program in a file
jarona-decompile --heap -d mem.dump           # scripts alive in a dump
jarona-decompile --pid com.game -d -o out.js  # scripts alive in a running app
```

## Choosing the release

The release is detected from the file. Run with `-s` to see the result:
`atom flavour` is the built-in atom table and `opcodes` is the opcode
numbering. `frida-2023` stands for Frida's fork from 2020-11 to 2023.

| Option | Effect |
|---|---|
| `--vanilla` | Force a stock QuickJS atom table |
| `--frida` | Force a Frida atom table |
| `--legacy-quickjs <DATE>` | Force a stock compiler from 2019-12-21 to 2020-09-06 |

This warning means that no known release fits the file:

```text
warning: no supported QuickJS release reads this file cleanly
```

The file is damaged, or comes from an unknown or modified runtime. Names
and code in the output may then be wrong.

### Early QuickJS byte code

Try `-s -d` first to inspect the selected atom and opcode tables. Early
compilers reused version bytes and sometimes entire tables. March and
April 2020 share a format. July and September use the same atoms, but
opcode `0xf5` can mean `is_function` or `typeof_is_undefined`. Other
instructions often tell which. When none does, detection prefers September
and a warning says so. Use `--legacy-quickjs YYYY-MM-DD` with a date listed above to resolve
ambiguity. It also works with `-c` and `--scan`. This is static analysis;
the early compilers do not require an installed JavaScript engine.

## Several modules in one file

A file compiled from several ES modules holds one blob per module. The
decompiler prints each module after a `/* ===== Module: <name> ===== */`
header. `tests/split_modules.awk` turns that output back into a source tree.
