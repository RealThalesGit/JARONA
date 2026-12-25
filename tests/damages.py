"""How many wrong outputs `--verify` points at.

    python3 tests/damages.py /path/to/quickjs [file.bin ...]
    python3 tests/damages.py /path/to/quickjs --older /path/to/older/jarona-decompile

The decompiled fixtures (or the files given) are damaged at random, one change
at a time, and compared with the original: each change should be reported.
With --older: the output of an older version for the functions of jumps.py.
Those that it gets wrong should be reported, and the others should not.
Nothing but the functions of jumps.py is run.
"""
import argparse
import random
import re
import runpy
import subprocess
import tempfile
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OPPOSITE = {
    "<": "<=", ">": ">=", "<=": "<", ">=": ">", "===": "!==", "!==": "===", "+": "-", "-": "+", "*": "/",
    "&&": "||", "||": "&&", "++": "--", "--": "++",
}


def damages(script):
    """Kind of change, place and new text."""
    for m in re.finditer(r"(?<![\w$.\"'])\d+(?![\w$.\"'])", script):
        yield "number", m.span(), str(int(m[0]) + 1)
    for m in re.finditer(r"(?<= )(<=|>=|<|>|===|!==|\+|-|\*|&&|\|\|)(?= )|\+\+|--", script):
        yield "operator", m.span(), OPPOSITE[m[0]]
    for m in re.finditer(r"^ +[\w$.]+\(.*\);\n", script, re.M):
        yield "no call", m.span(), ""
    for m in re.finditer(r"(?<=\.)[a-z]\w+", script):
        yield "name", m.span(), m[0] + "Z"
    for m in re.finditer(r"^ +(break|continue);\n", script, re.M):
        yield "no jump", m.span(), ""
    for m in re.finditer(r"^ +return( .+);\n", script, re.M):
        yield "no value", m.span(1), ""
    for m in re.finditer(r"^( +)(return .+);\n", script, re.M):
        yield "break for return", m.span(2), "break"


def reported(compiled, script, directory):
    """What `--verify` says when `script` is the output: None if it does not compile."""
    directory.mkdir()
    (directory / "bad.js").write_text(script)
    fake = directory / "qjsc"
    fake.write_text(f"#!/bin/sh\ncp '{directory}/bad.js' script.js\nexec '{qjsc}' \"$@\"\n")
    fake.chmod(0o755)
    done = run(binary, "--verify", directory, compiled)
    return None if "does not compile" in done.stderr else done.returncode != 0


def run(*command):
    return subprocess.run(command, capture_output=True, text=True, timeout=60)


def damaged(job):
    number, (path, script, (kind, (start, end), text)) = job
    found = reported(path, script[:start] + text + script[end:], work / str(number))
    if found is False and args.show:
        line = script.count("\n", 0, start) + 1
        print(f"missed: {path.name}:{line}: {kind}: {script.splitlines()[line - 1].strip()[:100]}")
    return kind, {None: "not compiled", True: "found", False: "missed"}[found]


def older(job):
    number, (kind, body) = job
    path, output = work / f"{number}.js", work / f"{number}.out.js"
    source = jumps["HEAD"] + f"{kind} f(c) {{ {body} L('end'); }}\n" + (
        "(async () => { for (const v of [0, 1, 2, 3]) { out = []; fs = []; n = 0; a = 1; let r;"
        " try { r = await run(f, v); } catch (e) { r = 'E' + e; } print(v, out.join(), r, a, fs.map(f => f()).join()); } })();\n"
    )
    path.write_text(source)
    if run(qjsc, "-c", "-o", path.with_suffix(".c"), path).returncode:
        return "all", "not compiled"
    run(args.older.resolve(), "-d", path.with_suffix(".c"), "-o", output)
    try:
        wrong = run(qjs, path).stdout != subprocess.run([qjs, output], capture_output=True, text=True, timeout=5).stdout
    except subprocess.TimeoutExpired:
        wrong = True
    found = reported(path.with_suffix(".c"), output.read_text(), work / str(number))
    if found != wrong and args.show:
        print("missed" if wrong else "false report", kind, body)
    if wrong:
        return "wrong output", "found" if found is not False else "missed"
    return "good output", "false report" if found is not False else "nothing reported"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("quickjs", type=Path)
    parser.add_argument("files", type=Path, nargs="*")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/jarona-decompile")
    parser.add_argument("--older", type=Path, help="take the output of this version")
    parser.add_argument("--count", type=int, default=5, help="changes of a kind for each file (default: 5)")
    parser.add_argument("--every", type=int, default=1, help="with --older: one of so many functions")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--show", action="store_true", help="print the ones that are missed")
    args = parser.parse_args()
    qjs, qjsc = (args.quickjs.resolve() / tool for tool in ("qjs", "qjsc"))
    binary = args.binary.resolve()
    rng = random.Random(args.seed)
    if args.older:
        jumps = runpy.run_path(str(ROOT / "tests/jumps.py"))
        check, jobs = older, list(jumps["bodies"]())[args.seed % args.every :: args.every]
    else:
        check, jobs = damaged, []
        for path in args.files or sorted((ROOT / "tests/fixtures").glob("*.bin")):
            # (a file that already has a difference says nothing)
            if run(binary, "--verify", qjsc, path).returncode:
                continue
            script = run(binary, "-d", path).stdout
            kinds = defaultdict(list)
            for damage in damages(script):
                kinds[damage[0]].append((path, script, damage))
            jobs += [job for same in kinds.values() for job in rng.sample(same, min(args.count, len(same)))]
    counts = defaultdict(Counter)
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(args.jobs) as pool:
        work = Path(tmp)
        for kind, result in pool.map(check, enumerate(jobs)):
            counts[kind][result] += 1
    for kind, results in sorted(counts.items()):
        print(f"{kind}: {dict(results)}")
