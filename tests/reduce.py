"""Shrink a program whose decompiled source behaves differently.

    python3 tests/reduce.py target/roundtrip-xxxx/123/input.js /path/to/quickjs

Removes lines and blocks, then parts of the expressions, for as long as the
difference stays, and prints what is left.  Runs the program: only for generated test programs.
"""
import argparse
import re
import subprocess
import tempfile
from pathlib import Path

from strip import strip_with


def differs(text):
    with tempfile.TemporaryDirectory() as tmp:
        def run(*cmd):
            return subprocess.run(cmd, cwd=tmp, capture_output=True, timeout=args.timeout)

        (Path(tmp) / "a.js").write_text(text)
        try:
            expected = run(qjs, "a.js")
            # a variable whose declaration was removed is no finding
            if expected.returncode or b"is not defined" in expected.stderr + expected.stdout:
                return False
            if run(qjsc, *strip, "-c", "-o", "a.c", "a.js").returncode:
                return False
            run(binary, "-d", "a.c", "-o", "b.js")
        except subprocess.TimeoutExpired:
            return False
        try:
            actual = run(qjs, "b.js")
        except subprocess.TimeoutExpired:
            return True
        return actual.returncode != 0 or actual.stdout != expected.stdout


def block_end(lines, i):
    """Index of the line that closes the block opened in line `i`."""
    depth = 0
    for k in range(i, len(lines)):
        depth += lines[k].count("{") - lines[k].count("}")
        if depth <= 0:
            return k
    return i


def candidates(lines, i, size):
    yield lines[:i] + lines[i + size:]
    if size == 1 and lines[i].rstrip().endswith("{"):
        j = block_end(lines, i)
        if j > i:
            yield lines[:i] + lines[j + 1:]
            yield lines[:i] + lines[i + 1:j] + lines[j + 1:]


def simpler(line):
    """The line with something in brackets, or an operand, made shorter."""
    for i, c in enumerate(line):
        if c in "([{":
            depth = 0
            for j in range(i, len(line)):
                depth += (line[j] in "([{") - (line[j] in ")]}")
                if depth == 0:
                    inner = line[i + 1:j]
                    texts = ["1", c + line[j], inner] if c == "(" else ["1", c + line[j]]
                    texts += [f"({part.strip()})" for part in re.split(r"&&|\|\||\?\?|[?:,;]", inner)]
                    yield from (line[:i] + text + line[j + 1:] for text in texts if len(text) < j + 1 - i)
                    break


def shorten(lines):
    """`lines` with every expression as short as it can be."""
    i = 0
    while i < len(lines):
        shorter = (lines[:i] + [text] + lines[i + 1:] for text in simpler(lines[i]))
        smaller = next((c for c in shorter if differs("\n".join(c))), None)
        lines, i = (smaller, i) if smaller else (lines, i + 1)
    return lines


def reduce(lines):
    size = max(len(lines) // 2, 1)
    while True:
        i, changed = 0, False
        while i < len(lines):
            smaller = next((c for c in candidates(lines, i, size) if differs("\n".join(c))), None)
            if smaller is None:
                i += size
            else:
                lines, changed = smaller, True
        if size > 1:
            size //= 2
        elif not changed:
            return lines


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("source", type=Path)
    parser.add_argument("quickjs", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/jarona-decompile"))
    parser.add_argument("--strip", action="store_true", help="compile without debug information")
    parser.add_argument("--timeout", type=float, default=1)
    args = parser.parse_args()
    qjs, qjsc = (args.quickjs.resolve() / tool for tool in ("qjs", "qjsc"))
    binary = args.binary.resolve()
    source, strip = args.source.read_text(), []
    if args.strip:
        strip, directive = strip_with(qjsc)
        source = directive + source
    if not differs(source):
        raise SystemExit("the program does not behave differently")
    print("\n".join(reduce(shorten(reduce(source.split("\n"))))))
