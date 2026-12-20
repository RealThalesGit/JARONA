#!/usr/bin/env python3
"""Dump a process's memory for `jarona-decompile --heap` (Linux, Android
with root).

Same output as tools/frida-dump.js: OUT (the bytes) and OUT.map (one line
per range: `<file offset> <address> <size> <protection> [path]`).  Use it
when a script keeps Frida's JavaScript thread busy, so that frida-dump.js
never gets to run, or when no Frida is at hand.

    proc-dump.py OUT --pid PID              dump a running process
    proc-dump.py OUT --delay 4 -- CMD...    start CMD, dump it after 4 s, kill it

Reading another process's memory needs ptrace rights over it (its parent,
the same user with ptrace_scope 0, or root).
"""

import argparse
import re
import subprocess
import sys
import time

SKIP = ("[vvar]", "[vsyscall]", "[vvar_vclock]")


def dump(pid, out, all_ranges):
    total = 0
    n = 0
    with open(f"/proc/{pid}/maps") as maps, open(f"/proc/{pid}/mem", "rb", 0) as mem, \
            open(out, "wb") as data, open(out + ".map", "w") as mp:
        for line in maps:
            f = line.split(maxsplit=5)
            perm = f[1]
            path = f[5].strip() if len(f) > 5 else ""
            if perm[0] != "r" or path in SKIP or re.match(r"/dev/(?!ashmem)", path):
                continue
            if not all_ranges and perm[1] != "w":
                continue
            a, b = (int(x, 16) for x in f[0].split("-"))
            try:
                mem.seek(a)
                chunk = mem.read(b - a)
            except (OSError, ValueError, OverflowError):
                continue
            mp.write(f"0x{total:x} 0x{a:x} {len(chunk)} {perm[:3]} {path}".rstrip() + "\n")
            data.write(chunk)
            total += len(chunk)
            n += 1
    print(f"wrote {total} bytes from {n} ranges to {out}", file=sys.stderr)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out")
    ap.add_argument("--pid", type=int)
    ap.add_argument("--delay", type=float, default=3.0)
    ap.add_argument("--all", action="store_true", help="also read-only mappings")
    ap.add_argument("cmd", nargs="*")
    a = ap.parse_args()
    if (a.pid is None) == (not a.cmd):
        ap.error("give either --pid or a command")
    if a.pid is not None:
        dump(a.pid, a.out, a.all)
        return
    p = subprocess.Popen(a.cmd)
    try:
        time.sleep(a.delay)
        dump(p.pid, a.out, a.all)
    finally:
        p.kill()
        p.wait()


if __name__ == "__main__":
    main()
