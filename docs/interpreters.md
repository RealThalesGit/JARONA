# How complete the ARM interpreters are

`--arch-interpret` reads a script by interpreting the code of a gadget. This
page estimates how much of that works. Figures marked *measured* come from a
test you can repeat (see the end); the others are a judgement.

Last updated: December 2026.

## In short

| Part | Estimate | Based on |
| --- | --- | --- |
| ARM64 instructions in Frida's gadgets | about 100% | measured: 99.88% of a listing whose rest is data and system calls |
| ARM32 (Thumb and ARM) instructions in Frida's gadgets | about 100% | measured: 99.65% of a listing whose rest is data and code of the other mode |
| ARM64, all a program may use | about 95% | the missing families below |
| ARM32, all a program may use | about 98% | the missing families below |
| Scripts for a stock gadget | about 100% | measured: Frida 14.0 to 17.25 |
| Scripts for a modified gadget | about 90% | the few modified gadgets tried; each one is different |
| Running a script to its end | 0% | not a goal: use `--runtime` |

## Instructions

| Family | ARM64 | ARM32 |
| --- | --- | --- |
| Integers, branches, loads and stores | complete | complete, ARM and Thumb |
| Exclusive and atomic access | complete | complete |
| Parallel and saturating arithmetic | – | complete |
| Floating point, 16, 32 and 64 bits | complete | complete |
| Vectors (NEON), with structure loads | complete | complete |
| Dot products, complex numbers, `sqrdmlah` | complete | complete |
| Products of mixed bytes, and of matrices of them (`usdot`, `smmla`) | complete | missing |
| AES, SHA-1, SHA-256, CRC-32 | complete | complete |
| SHA-512, SHA-3, SM3, SM4 | complete | not in this architecture |
| Pointer authentication | complete, but pointers are never signed (`pacga` is missing) | – |
| `bfloat16`, memory tagging, SVE, SME, later additions (`cpy`, `ls64`) | missing | missing or not there |
| System calls (`svc`) | refused on purpose | refused on purpose |

No official gadget was found to need any of the missing ones to read a
script. An instruction that is not known ends the attempt: it never gives a
wrong result silently.

Rounding is always to the nearest, floating-point exceptions are not
recorded, and there is only one thread.

## Reading scripts

| Way | Gadgets |
| --- | --- |
| Comparing opcodes and interpreting the string reader | Frida 16.2 to 17.23 |
| Interpreting the gadget's whole loader | Frida 14.0 to 17.25, tried with 14.0.0, 14.2.0, 14.2.17, 14.2.18, 15.2.2, 16.1.11, 16.7.19, 17.2.10, 17.16.4 and 17.25.0 |

The second one also reads files whose every number is scrambled, and is used
when the first cannot read the script. Renumbered opcodes are undone in both. What is still missing:

- **Renumbered opcodes, if the interpreter of the gadget was compiled very
  differently** from the original's: some opcodes may be taken for similar
  ones. JARONA warns. This includes comparing with the wrong release; if the
  gadget hides its own, give it with `--gadget-release`.
- **Keys from elsewhere.** A gadget that asks the app, a server or the system
  for its key cannot be followed.
- **A script inside the gadget**, or functions decrypted only when they run.
- **frida-server and frida-agent** were not tried. Neither was V8, which has
  a format of its own.
- **Gadgets for x86.** Only ARM is interpreted.

## How it was checked

- About 700,000 random instructions gave the same registers, flags and
  memory as [Unicorn](https://www.unicorn-engine.org/), except where Unicorn
  is wrong (`ldsmin` and `ldsmax` of negative numbers, `fcvtzs` to 16 bits,
  the 64-bit `vcmla.f32` by element) or refuses what processors allow (atomic
  access to unaligned addresses).
- Unicorn does not know `usdot`, `smmla` and such, nor half precision on
  ARM32. Their decoding agrees with LLVM; what they compute is only checked
  by a few unit tests.
- 60 scripts through 8 QuickJS builds with renumbered opcodes and changed
  strings: 476 of 480 came out identical. Four have an opcode taken for a
  similar one, which JARONA warns about.
- Official gadgets of eight releases from 14.0.0 to 17.25.0, for ARM64 and
  ARM32, with their opcodes renumbered by a test script: every opcode is
  told, and 118 of 118 scripts renumbered the same way came out identical.
  (Only the numbers were changed: a gadget compiled again is harder.)
- Real scripts through official gadgets give the same JavaScript as the usual
  reader.

## Repeat the measurements

Instructions, from any gadget (`armv7a` for ARM code; data between functions
is listed as code too, so the figure is a lower limit):

```bash
llvm-objdump -d --mattr=+all --triple=aarch64 gadget.so > listing.txt
llvm-objdump -d --mattr=+neon,+vfp4,+crypto,+hwdiv --triple=thumbv7a-linux-gnueabihf gadget32.so > listing.txt
JARONA_LISTING=$PWD/listing.txt cargo test --release --lib coverage -- --ignored --nocapture
```

Scripts, with an official gadget and a directory of scripts for that release:

```bash
JARONA_GADGET=/path/to/gadget.so JARONA_SCRIPTS=/path/to/scripts \
  cargo test --release --lib loads_like -- --ignored --nocapture
```
