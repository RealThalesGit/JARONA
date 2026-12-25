#!/usr/bin/env python3
"""How many tests of the JavaScript standard still pass once decompiled.

    git clone --depth 1 https://github.com/tc39/test262
    python3 tests/test262.py /path/to/quickjs /path/to/test262 [--strip]

Each test that QuickJS passes is compiled, decompiled and run again. Left out
are modules and the tests of programs that must not compile. The tests come in
a random order that --seed decides; --count 0 takes all of them.
"""

import argparse
import collections
import os
import random
import re
import shutil
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from strip import strip_with

ROOT = Path(__file__).resolve().parent.parent
TEXT = {"encoding": "utf-8", "errors": "surrogateescape", "newline": ""}


def run(command, cwd):
    try:
        done = subprocess.run(command, capture_output=True, timeout=10, cwd=cwd)
    except subprocess.TimeoutExpired:
        return False, "timeout"
    return done.returncode == 0, (done.stdout + done.stderr).decode("utf-8", "replace")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("quickjs", type=Path, help="build directory with qjs and qjsc")
    parser.add_argument("test262", type=Path, help="copy of the test262 repository")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/jarona-decompile")
    parser.add_argument("--part", default="language", help="directory of test262/test (default: language)")
    parser.add_argument("--count", type=int, default=2000)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--strip", action="store_true", help="compile without debug information")
    parser.add_argument("--jobs", type=int, default=min(4, os.cpu_count() or 1))
    args = parser.parse_args()
    quickjs, suite, binary = args.quickjs.resolve(), args.test262.resolve(), args.binary.resolve()

    tests = sorted(p for p in (suite / "test" / args.part).rglob("*.js") if "_FIXTURE" not in p.name)
    if not tests:
        parser.error(f"no tests in {suite / 'test' / args.part}")
    random.Random(args.seed).shuffle(tests)
    tests = tests[: args.count or None]
    work = ROOT / "target/test262-failures"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    strip, directive = strip_with(quickjs / "qjsc") if args.strip else ([], "")

    def check(numbered):
        number, path = numbered
        text = path.read_bytes().decode("utf-8", "surrogateescape")
        header = re.search(r"/\*---(.*?)---\*/", text, re.S)
        header = header[1] if header else ""
        if re.search(r"^negative:", header, re.M) or re.search(r"flags:.*\b(module|raw)\b", header):
            return "left out", path, ""
        listed = re.search(r"includes:\s*\[(.*?)\]", header, re.S)
        if listed:
            includes = [x.strip() for x in listed[1].split(",") if x.strip()]
        else:
            includes = re.findall(r"^\s+-\s+(\S+\.js)\s*$", header, re.M)
        waits = bool(re.search(r"flags:.*\basync\b", header))
        harness = ["assert.js", "sta.js"] + ["doneprintHandle.js"] * waits + includes
        options = [x for name in harness for x in ("-I", suite / "harness" / name)]
        base = work / str(number)
        source, compiled, output = (base.with_suffix(s) for s in (".js", ".c", ".out.js"))
        strict = '"use strict";\n' if "onlyStrict" in header else ""

        def passes(script):
            ok, printed = run([quickjs / "qjs", *options, script], work)
            return ok and (not waits or "AsyncTestComplete" in printed), printed

        with open(source, "w", **TEXT) as file:
            file.write(directive + strict + text)
        if not passes(source)[0]:
            result = "original fails", path, ""
        elif not run([quickjs / "qjsc", *strip, "-c", "-o", compiled, source], work)[0]:
            result = "not compiled", path, ""
        else:
            ok, printed = run([binary, "-d", compiled, "-o", output], work)
            if ok:
                # (the names of functions show in the results of some)
                with open(output, **TEXT) as file:
                    script = file.read()
                with open(output, "w", **TEXT) as file:
                    file.write(directive + script)
                ok, printed = passes(output)
            if not ok:
                reason = printed.strip().split("\n")[0][:150]
                return "failed", path, f"{number}: {path.relative_to(suite / 'test')}: {reason}"
            result = "passed", path, ""
        for file in (source, compiled, output):
            file.unlink(missing_ok=True)
        return result

    counts = collections.Counter()
    with ThreadPoolExecutor(args.jobs) as pool:
        for result, _, message in pool.map(check, enumerate(tests)):
            counts[result] += 1
            if message:
                print(message)
    compared = counts["passed"] + counts["failed"]
    print(dict(counts))
    print(f"{counts['passed']} of {compared} pass once decompiled ({100 * counts['passed'] / max(compared, 1):.2f} %)")
    print(f"failures: {work}" if counts["failed"] else "no failures")


if __name__ == "__main__":
    main()
