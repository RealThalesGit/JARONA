"""Every combination of a loop or block, a statement in it, a jump and what follows.

    python3 tests/jumps.py /path/to/quickjs [--strip]

Each one is compiled, decompiled and run on four values: the result must be
that of the original.
"""
import argparse
import itertools
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

OUTER = {
    "once": "do { %s } while (0);",
    "once, with effects": "do { %s } while (((--c) && (a = L(c)), null));",
    "do": "do { %s } while (L(--c) > 0);",
    "for": "for (let i = 0; i < 2; i++) { %s }",
    "while": "while (c-- > 0) { %s }",
    "of": "for (const v of [1, 2]) { %s }",
    "in": "for (const v in { p: 1, q: 2 }) { %s }",
    "block": "l: { %s }",
    "try block": 'l: try { %s } finally { L("F"); }',
}
JUMPS = ["break;", "continue;", "break l;", 'return L("r");', "return;", "throw 1;"]
INNER = [
    "if (c > 1) { J }",
    'if (c > 1) { J } else { L("e"); }',
    'if (c == 1) L("o"); else if (c) { J } else { L("e"); }',
    'switch (c) { case 0: L("0"); break; case 2: J default: L("d"); }',
    "switch (c | 0) { case 0: default: if (c > 1) { J } }",
    'switch (c) { case 1: L("1"); case 3: if (a) { J } L("m"); }',
    'switch (c) { default: L("d"); J case 1: L("1"); }',
    'try { if (c > 1) { J } L("t"); } catch (e) { L("c"); }',
    'try { if (c) { J } L("t"); } finally { L("f"); }',
    'try { if (c) throw 2; L("t"); } catch (e) { if (c > 1) { J } L("c"); }',
    'if (c) { if (c > 1 || L(0)) { J } L("n"); }',
    'if (c && (L(c), c > 1)) { J } else L("z");',
]
AFTER = ["", 'L("x");', 'if (c) L("y");', 'try { L("u"); } finally { }', "let k = c + 1; L(() => k);"]
HEAD = """var a = 1, out = [], n = 0;
function L(x) { if (++n > 60) throw "too long"; out.push(typeof x === "function" ? x() : x); return x; }
"""
PER_FILE = 40


def bodies():
    for (name, outer), jump, inner, after in itertools.product(OUTER.items(), JUMPS, INNER, AFTER):
        block = name in ("block", "try block")
        if block and (jump == "continue;" or jump == "break;" and not inner.startswith("switch")):
            continue
        label = "l: " if jump == "break l;" and not block else ""
        yield label + outer % f"{inner.replace('J', jump)} {after}"


def check(group):
    index, group = group
    source = "".join(f"function f{k}(c) {{ {body} L('end'); }}\n" for k, body in enumerate(group))
    for k in range(len(group)):
        source += (
            f"for (const v of [0, 1, 2, 3]) {{ out = []; n = 0; a = 1; let r;"
            f" try {{ r = f{k}(v); }} catch (e) {{ r = 'E' + e; }} print({k}, v, out.join(), r, a); }}\n"
        )
    path = work / f"{index}.js"
    path.write_text(('"use strip";\n' if args.strip else "") + HEAD + source)
    subprocess.run([qjsc, "-c", "-o", path.with_suffix(".c"), path], check=True, capture_output=True)
    decoded = path.with_suffix(".out.js")
    subprocess.run([binary, "-d", path.with_suffix(".c"), "-o", decoded], check=True, capture_output=True)
    want = subprocess.run([qjs, path], capture_output=True, text=True).stdout.splitlines()
    try:
        got = subprocess.run([qjs, decoded], capture_output=True, text=True, timeout=20).stdout.splitlines()
    except subprocess.TimeoutExpired:
        got = []
    if want == got:
        return []
    wrong = {int(line.split()[0]) for line in set(want) - set(got)}
    return [group[k] for k in sorted(wrong)] or [f"group {index}: more output"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("quickjs", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/jarona-decompile"))
    parser.add_argument("--strip", action="store_true", help="compile without debug information")
    args = parser.parse_args()
    qjs, qjsc = (args.quickjs.resolve() / tool for tool in ("qjs", "qjsc"))
    binary = args.binary.resolve()
    functions = list(bodies())
    groups = [functions[i : i + PER_FILE] for i in range(0, len(functions), PER_FILE)]
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(4) as pool:
        work = Path(tmp)
        wrong = [body for found in pool.map(check, enumerate(groups)) for body in found]
    for body in wrong:
        print(body)
    print(f"{len(functions)} functions, {len(wrong)} wrong")
    raise SystemExit(bool(wrong))
