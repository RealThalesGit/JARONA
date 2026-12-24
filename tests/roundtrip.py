"""Compare generated test programs with their QuickJS bytecode round trips.

Pass a trusted generator exposing G(seed).program(), and a directory containing
qjs and qjsc. Only generated test programs are executed.
"""
import argparse
import concurrent.futures
import json
import runpy
import shutil
import subprocess
import tempfile
from collections import Counter
from pathlib import Path


def program(g):
    return g.program() if modern else g.program(modern=False)


def check(seed):
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        cwd = Path(tmp)
        source = cwd / "input.js"
        source.write_text(directive + program(generator(seed)))
        stage = "original"
        try:
            def run(*cmd):
                return subprocess.run(cmd, cwd=cwd, capture_output=True, timeout=5)

            expected = run(qjs, source.name)
            if expected.returncode:
                (cwd / "expected.txt").write_bytes(expected.stdout + expected.stderr)
                status = "original_error"
            else:
                stage = "compile"
                compiled = run(qjsc, *strip_option, "-c", "-o", "input.c", source.name)
                if compiled.returncode:
                    status = "compile_error"
                else:
                    stage = "decompile"
                    result = run(binary, "-d", "input.c", "-o", "decoded.js")
                    if result.returncode or b"panicked" in result.stderr:
                        status = "decompile_error"
                    else:
                        stage = "decoded"
                        actual = run(qjs, "decoded.js")
                        if actual.returncode:
                            status = "decoded_error"
                        elif actual.stdout != expected.stdout or actual.stderr != expected.stderr:
                            status = "different"
                        else:
                            return seed, "passed"
                        (cwd / "actual.txt").write_bytes(actual.stdout + actual.stderr)
                (cwd / "expected.txt").write_bytes(expected.stdout + expected.stderr)
        except subprocess.TimeoutExpired:
            status = stage + "_timeout"
        dest = output / str(seed)
        dest.mkdir(exist_ok=True)
        for path in cwd.iterdir():
            path.replace(dest / path.name)
        return seed, status


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("generator", type=Path)
    parser.add_argument("quickjs", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/jarona-decompile"))
    parser.add_argument("--count", type=int, default=7200)
    parser.add_argument("--first", type=int, default=0, help="first seed")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--strip", action="store_true", help="compile without debug information")
    args = parser.parse_args()
    generator = runpy.run_path(str(args.generator))["G"]
    qjs, qjsc = (args.quickjs.resolve() / tool for tool in ("qjs", "qjsc"))
    binary = args.binary.resolve()
    probe = subprocess.run([qjs, "-e", "class A { static {} }"], capture_output=True)
    # (only generate_modern.py writes anything that recent)
    modern = probe.returncode == 0 or args.generator.name != "generate_modern.py"
    directive, strip_option = "", []
    if args.strip:
        # QuickJS 2025 replaced the directive by an option of qjsc
        usage = subprocess.run([qjsc, "-h"], capture_output=True, text=True)
        if "\n-s " in usage.stdout + usage.stderr:
            strip_option = ["-s"]
        else:
            directive = '"use strip";'
    Path("target").mkdir(exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix="roundtrip-", dir="target")).resolve()
    print(output, flush=True)
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        results = dict(pool.map(check, range(args.first, args.first + args.count)))
    (output / "results.json").write_text(json.dumps(results, indent=2))
    print(Counter(results.values()))
    failed = any(status != "passed" for status in results.values())
    if not failed:  # keep only the programs that need a look
        shutil.rmtree(output)
    raise SystemExit(int(failed))
