# Recover a script from an Android app

This guide takes the script out of a running app, on the phone itself, and
saves it as JavaScript. No computer, Python or Frida is needed.

It works for apps with a Frida gadget, or another library with QuickJS
inside, also when the script is downloaded or decrypted while the app runs.

## What you need

- **Root**, on the phone or in an Android virtual machine. Android does not
  let an app read the memory of another one without it.
- **A terminal app**, such as Termux.
- **The app running, with its script loaded.** The script is read from
  memory: before it is loaded, there is nothing to find.

Mods written only in native code have no script to recover.

## 1. Install JARONA

Download the Android package from the
[releases page](https://github.com/RealThalesGit/JARONA/releases), or from
"Artifacts" in the latest run of the
[CI](https://github.com/RealThalesGit/JARONA/actions/workflows/ci.yml).
To see which one your device needs:

```bash
getprop ro.product.cpu.abi
```

| Answer | Package |
|---|---|
| `arm64-v8a` | `jarona-android-arm64` |
| `armeabi-v7a` | `jarona-android-arm32` |
| `x86_64` | `jarona-android-x86_64` |

Extract it and put `jarona-decompile` in the Download folder. (The other
program of the ARM64 package, `jarona-host-arm32`, is not needed here: it is
for [`--runtime` with 32-bit gadgets](memory.md#android--termux).) Android does
not run programs from there, so copy it, in a root shell:

```bash
su
cp /sdcard/Download/jarona-decompile /data/local/tmp/
chmod 755 /data/local/tmp/jarona-decompile
```

## 2. Find the name of the app

```bash
pm list packages -3
```

This lists the installed apps, such as `package:com.example.game`. The name
is what follows `package:`.

## 3. Recover the script

Open the app and wait until the mod works, for example until its menu
appears. Leave it open, go back to the terminal and run, as root:

```bash
/data/local/tmp/jarona-decompile --pid com.example.game -d -o /sdcard/Download/script.js
```

The app stops for a moment and goes on by itself. The messages tell what
was found:

```text
info: process 12345: 16384 KiB of memory without a name read
info: 64-bit image: 804 function object(s) in 1 runtime(s), 2 script(s)
info: #0 at 0x7963...: source /agent.js, atoms frida, opcodes vanilla, 607 functions
info: #1 at 0x7963...: source /_frida.js, ... (Frida runtime, skipped: --all)
```

The script is now in `script.js`, in the Download folder. Frida's own
scripts are left out.

## If it does not work

| Message | What to do |
|---|---|
| `Permission denied` | The shell is not root: run `su` first |
| `no process named ...` | Open the app, and check its name (step 2) |
| `several processes named ...` | Use one of the numbers listed instead of the name |
| `no QuickJS runtime ...` | Wait until the mod works, then try again. The app may also not use QuickJS |
| `top level freed` | Part of the script had already been deleted from memory: see below |

**Top level freed.** QuickJS deletes the main code of a script once it has
run; functions still in use remain. Close the app, open it again and run the
command sooner.

**The app stays frozen.** This happens only if JARONA itself was killed.
Resume the app with `kill -CONT $(pidof com.example.game)`.

**Short names such as `a` or `Ot`.** The author shortened them before
compiling. The original names are not in memory.

## Keep the memory

`--save-dump` also saves what was read, to look at it again later or on a
computer:

```bash
/data/local/tmp/jarona-decompile --pid com.example.game -d -o /sdcard/Download/script.js \
  --save-dump /sdcard/Download/mem.dump
jarona-decompile --heap -d mem.dump -o script.js      # on the computer
```

Copy both files, `mem.dump` and `mem.dump.map`.

> [!WARNING]
> A dump may hold private data of the app, such as the session of your
> account. Do not share it.

More about what can be recovered, and the other ways to do it:
[Scripts in memory](memory.md).
