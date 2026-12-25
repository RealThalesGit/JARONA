# Scripts in memory

| You have | Use |
|---|---|
| The script, and a PC | [`--runtime`](#running-a-script-on-a-pc) |
| A rooted device, or a Linux process | [`--pid`](#reading-a-running-process) |
| A device with the app running | [`tools/jarona-frida.py`](#device-capture) |
| A memory dump | [`--heap`](#reading-a-dump-by-hand), then [`--scan`](#finding-serialised-byte-code) |
| An APK or library | [`--scan`](#finding-serialised-byte-code) |

Some Frida agents are never stored as plain byte code: they are decrypted
or downloaded at run time. Once the runtime has loaded a script, the
serialised byte code is freed and only live QuickJS objects remain.
`--heap` rebuilds the scripts from those objects (`JSFunctionBytecode`,
the runtime's atom table, the constant pools).

## Running a script on a PC

No device is needed: `--runtime` runs the script in a real Frida
runtime, then reads its memory:

```bash
jarona-decompile --runtime -d libscript.so -o out.js
jarona-decompile --runtime --wait 20 -d agent.js       # source works too
jarona-decompile --runtime --gadget 17.20.0 -d agent.js
```

The output is the script itself, decompiled as without `--runtime`,
followed by the code found **only in memory**: what the script decrypted,
downloaded or evaluated. Each such part starts with a comment:

```js
/* ===== only in memory: #1 at 0x7fd7b3e7e720: source <input>, ... ===== */
var late_7fd7b592c340 = function(q) {
```

If the script has no hidden code, or the gadget cannot run it, the output
is the same as without `--runtime`, and a message on stderr says so. For
JavaScript source, and for files only a modified gadget can read, what is
in memory is printed.

QuickJS frees the top level of a script as soon as it has run. On Linux and
Android, JARONA therefore pauses the process many times while the script
starts and keeps the images that hold a live top level. If the output says
`top level freed`, the script was faster: run the command again.

- The Frida gadget of the script's release is downloaded once from
  github.com/frida (with curl or wget) and unpacked by JARONA itself (no
  `xz` needed): 16.1.11 for QuickJS 2023 byte code, 16.7.19 for QuickJS 2024
  byte code and for source. `--gadget` picks another release or a local
  gadget file. The cache is
  `~/.cache/jarona` (`%LOCALAPPDATA%\jarona\cache` on Windows).
- What the script prints is shown as `[script]` lines.
- No gadget is chosen for other releases, Frida 14 included: pass
  `--gadget`.
- For Frida 17.24+ (QuickJS 2026), the gadget cannot load byte code
  directly from a file. Decompile with `-d`, review the JavaScript, then
  run it explicitly with `--runtime --gadget 17.32.1` if needed.
  A local `--gadget FILE` always receives the original input bytes.
- `--save-dump FILE` keeps the memory that was read, for `--heap`.
- No root or administrator rights are needed, and by default the script has
  **no network**: loaders download and `eval` their payload, so pass
  `--allow-network` only when you mean to let one reach its server.
  On Linux, network isolation still allows access to local files.
  Use a disposable VM for untrusted libraries or scripts.

  | System | Host process | Network isolation | Memory |
  |---|---|---|---|
  | Linux (x86_64, x86, arm64, armhf) | `sleep` with the gadget in `LD_PRELOAD` | own user and network namespace (`unshare -rn`) | `/proc/<pid>/mem` |
  | Android / Termux (arm64, arm, x86_64, x86) | the same, Android gadget | none: Android apps cannot make namespaces, so `--allow-network` is required | `/proc/<pid>/mem` |
  | Windows (x86_64, x86, arm64) | `jarona-decompile` itself loads the gadget DLL | AppContainer without capabilities (no network, no access to your files) | `ReadProcessMemory` |

  The Android path has been run in Termux on an ARM64 device with an ARM32
  gadget. The Windows path is only compile-checked: its memory layout
  (MSVC) is tested against QuickJS built with the same layout, but it has
  not been run on Windows yet.
- On a PC the game is not there (no Java, no game library), so scripts
  that wait for it keep less code alive than on a phone. Use
  `tools/jarona-frida.py` on a device for those.

## Using your own gadget

`--gadget FILE` uses a local library instead of downloading one. It must
be built for the same system and architecture as the host process.
For an ARM gadget on another processor, see
[`--arch-interpret`](#scripts-only-a-modified-gadget-can-load), which only reads.

JARONA copies it under its own name to a temporary directory and tells it
which script to run in a file next to it: for `mygadget.so`, `mygadget.config`
and `mygadget.config.so`. If your gadget looks for another name, give it:

```bash
jarona-decompile --runtime -d --gadget ./mygadget.so --gadget-config my.cfg script.so
```

A gadget that finds no configuration waits for a connection and runs
nothing. JARONA then reports that the gadget "runs no script". A gadget
with a built-in configuration or script ignores the one JARONA writes, and
cannot be used this way.

### Scripts only a modified gadget can load

Some apps ship a gadget whose QuickJS numbers its instructions differently
and keeps the strings of its scripts encrypted. Give JARONA the gadget the
script comes with, and it reads the script without running anything:

```bash
jarona-decompile -d --gadget ./libgadget.so --arch-interpret script.so
```

`--arch-interpret` takes the processor from the gadget; `--arch-interpret
arm64` or `arm32` names it. On a device that can load the gadget, `--runtime`
[runs it](#using-your-own-gadget) instead, without the interpreters. With
both options, the script is read first and then run.

JARONA finds the opcode tables of the gadget and compares its code with
Frida's own gadget of the same release, which it downloads once. Strings are
decrypted by interpreting the function of the gadget that reads them. The
gadget itself is never loaded or started.

If that does not read the script, because the whole format is scrambled or
the release is older or unknown, JARONA interprets the gadget's own loader in
simulated memory and recovers the script from there.

- It works for **ARM64 and 32-bit ARM** gadgets made from Frida 14.0 to
  17.25, on any computer: no device of that architecture is needed.
  Renumbered opcodes are undone for Frida 14.0 to 17.25. If the gadget hides
  its release, `--gadget-release 16.1.11` says which original to compare.
- The gadget must be the one that loads the script. Otherwise JARONA says
  that the script does not seem to be made for it.
- A warning names instructions that may have been taken for similar ones.
- [How complete the interpreters are](interpreters.md) lists what is missing.
- Encryption of whole functions, or of a script inside the gadget, is not
  undone. With `--runtime`, `--heap` and `--pid`, `--gadget` makes the
  functions found in memory readable too.

### Modified runtimes

A modified QuickJS can keep its table of atoms elsewhere in `JSRuntime`, or
have the built-in atoms in another order, or with others added between them:
all are found by the names in the table, without the gadget.

One that has an instruction set of its own, rather than the opcodes of QuickJS
with other numbers, is not read: its functions are marked as not readable.

## Android / Termux

JARONA prefers `$PREFIX/bin/sleep` and falls back to `/system/bin/sleep`.
Some Android devices restrict reading the system executable's ELF header.
In Termux, install `coreutils` if `$PREFIX/bin/sleep` is missing. To select
a readable, dynamically linked host explicitly, use
`--runtime-host "$PREFIX/bin/sleep"`. Its architecture and bitness must
match the Android Gadget. `--allow-network` permits network access; it
does not grant file or process permissions.

On ARM64 Android with 32-bit app support (`armeabi-v7a`), a 64-bit
JARONA can start a 32-bit host for an **Android ARM32** Gadget. The host,
`jarona-host-arm32`, is in the `jarona-android-arm64` package. To build it
yourself, on Linux with the Android NDK:

```bash
"$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/armv7a-linux-androideabi21-clang" \
  -Os -fPIE -pie -Wl,-z,max-page-size=16384 tools/jarona-host.c -o jarona-host-arm32
```

Copy the host into Termux's home directory, then run:

```bash
chmod +x ./jarona-host-arm32
./jarona-host-arm32 --check
./jarona-decompile --runtime -d --allow-network --runtime-host ./jarona-host-arm32 \
  ./script.so -o script.js
```

The host produces nothing by itself: JARONA starts it to load the Gadget.
Use the host of the same JARONA version: older ones relied on `LD_PRELOAD`,
which Termux removes when a 64-bit program starts a 32-bit one.
JARONA downloads the Gadget for the architecture of the host; add
`--gadget ./gadget.so` to use your own. The same works on Linux x86_64 with
a host built by `gcc -m32`, for the x86 Gadget.

The check should print `jarona-host: 32-bit OK`. It tests the executable
and Android's 32-bit linker only. Loading the Gadget also requires its
32-bit dependencies and permission to read the child process's memory.

## Reading a running process

`--pid` reads the memory of a process that is already running and rebuilds
its scripts, on the device itself. Use it for apps whose gadget gets its own
script, from a server or from the app: nothing has to be loaded or
configured. The [Android guide](android.md) goes through it step by step.
In a root shell (Android, or Linux with `sudo`):

```bash
jarona-decompile --pid com.example.game -d -o script.js
jarona-decompile --pid 12345 -d --save-dump mem.dump   # keep the memory too
```

- The target is a process number, a program name or an Android package. If
  several processes have the name, JARONA lists their numbers.
- The app is paused while its memory is read, and goes on afterwards, also
  if JARONA fails or is interrupted. (Only `kill -9` leaves it paused:
  `kill -CONT <PID>` resumes it.)
- Frida keeps its scripts in memory without a name, often a few MiB. Only
  if no script is found there, everything but the Java heap is read.
- `--save-dump` writes the memory that was read and its `.map`, to be read
  again with `--heap`. It may hold private data of the app, such as session
  tokens.
- If the output says `top level freed`, try again sooner after the start of
  the app: see [what can be recovered](#what-can-be-recovered).

## Device capture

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

## Reading a dump by hand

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
Frida 14 to 17.23 (QuickJS 2020-09 to 2024 releases), Frida 17.24 and later
(QuickJS 2026), and stock QuickJS of the same releases, 32-bit and 64-bit,
little-endian, built by GCC/Clang (Linux, Android) or MSVC (the Windows
gadgets lay their structures out differently). Android's tagged heap
pointers are handled.

### What can be recovered

This applies to `--heap`, `--pid` and the part added by `--runtime`. Only what
is still alive can be recovered. Once a script has run, its
top-level code is freed, together with nested functions that never became
closures. Functions kept by hooks, callbacks and exports survive. They are
printed as `name_<address> = function (…) {…}`, with byte code identical to
the original. Classes are not rebuilt (their methods are printed one by
one). Constants that cannot be read (tagged templates in a Windows gadget,
BigFloat) become `undefined`, with a warning.

## Finding serialised byte code

`--scan` looks for serialised byte code instead. It finds
scripts embedded in APKs and libraries, or a copy that is still in memory.
A cheap structural prefilter runs first, then a full parse, which must be
consistent: the atom references must match the table exactly. Random bytes and partial copies are therefore rejected, and a
150 MB dump is scanned in about 10 seconds. `--extract DIR` saves each
program found.
