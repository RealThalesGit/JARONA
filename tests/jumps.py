"""Every combination of a loop or block, a statement in it, a jump and what follows,
and of a loop without a condition, what is around it and the way out of it,
and of a loop in a loop, with functions that keep the variables.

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

from strip import strip_with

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
# Loops without a condition: nothing but `B` leaves them, often with a value
# made in that round, and the code after them is never reached.
ENDLESS = [
    "while (true) { B }", "for (;;) { B }", "do { B } while (true);", "for (let i = 0; ; i++) { L(i); B }",
    "while (true) { for (;;) { B } }", "l: while (true) { while (true) { B continue l; } }",
]
AROUND = [
    "X",
    'try { X } finally { L("F"); }',
    'try { X } catch (e) { return L("C"); }',
    'try { X } catch { L("C"); } finally { L("F"); }',
    "for (const v of I()) { X }",
    'for (const v of I()) { if (c > 1) { X } L("n"); }',
    "for (const v in { p: 1, q: 2 }) { X }",
    'try { for (const v of I()) { X } } finally { L("F"); }',
    'for (const v of I()) { try { X } finally { L("F"); } }',
    "for (const v of I()) { for (const u of I()) { X } }",
    'try { try { X } finally { L("f"); } } finally { L("F"); }',
    "switch (c) { case 0: case 1: X default: L(4); }",
    'if (c) { X } else { L("e"); }',
    "for await (const v of I()) { X }",
]
# (`w` is 0, 1, 2 or 3; another one each time)
WAYS_OUT = [
    "if (w) { return w; }",
    "if (w) return w; L(5);",
    "if (!w) continue; return w;",
    "if (w) { if (w > 1) { a = w; } return w; }",
    "const u = w === 1 ? null : w; if (u) { if (u > 2) { a = u; } return u; }",
    "if (w > 2) { return w; } else if (w > 1) { return [w, a]; }",
    "if (w > 1) return () => w;",
    "if (w > 1) return w + 1;",
    "if (w > 1) return L(w);",
    "if (w > 1) return w > 2 ? w : a;",
    "if (w > 1) return w > 2 && w;",
    "if (w > 1) return;",
    "if (w > 1) throw w;",
    "if (w > 1) { a = w; break; }",
    "switch (w) { case 1: L(6); break; case 2: return w; case 3: a = w; }",
    'try { if (w > 1) return w; } finally { L("t"); }',
    'try { if (w > 1) throw w; } catch (e) { return e; }',
]
KINDS = {
    "function": "%s",
    "async function": "await %s",
    "function*": "yield %s",
    "async function*": "yield %s",
}
# A loop in a loop.  The functions given to `K` keep the variable of a round.
LOOPS = [
    "while (true) { B }", "for (let X = 0; ; X++) { K(() => X); B }", "for (let X = 0; ; X++) { B }",
    "for (let X = 0; X < 3; X++) { K(() => X); B }", "do { let X = c; K(() => X); B } while (L(c) > 0);",
]
BEFORE = ["", "for (let i = 0; i < 2; i++) { K(() => i); if (c > 2) return i; }"]
WHOLE = ["X", "for (;;) { X }"]
FIRST = ["", "if (L(--c) < 0) break l;", "if (L(--c) < 0) return L(7);"]
INSIDE = ["break;", "break l;", "continue;", "continue l;", 'return "r";']
LAST = ["", "if (c < 1) return 1;"]
HEAD = """var a = 1, out = [], n = 0, fs;
function K(f) { if (fs.push(f) > 60) throw "too long"; }
function L(x) { if (++n > 60) throw "too long"; out.push(typeof x === "function" ? x() : x); return x; }
function* I() { try { yield 1; yield 2; } finally { L("I"); } }
function show(x) { return typeof x === "function" ? "f" + x() : x; }
async function run(f, c) {
  let r = f(c), x;
  if (!r || !r.next) return show(await r);
  for (; !(x = await r.next(x && x.value)).done; ) out.push("y");
  return show(x.value);
}
"""
PER_FILE = 40


def bodies():
    """The kind of function, and what is in it."""
    for (name, outer), jump, inner, after in itertools.product(OUTER.items(), JUMPS, INNER, AFTER):
        block = name in ("block", "try block")
        if block and (jump == "continue;" or jump == "break;" and not inner.startswith("switch")):
            continue
        label = "l: " if jump == "break l;" and not block else ""
        yield "function", label + outer % f"{inner.replace('J', jump)} {after}"
    for (kind, value), around, loop, out in itertools.product(KINDS.items(), AROUND, ENDLESS, WAYS_OUT):
        if "await" in around and "async" not in kind:
            continue
        body = f"const w = {value % 'L(c++ % 4)'}; {out}"
        yield kind, around.replace("X", loop.replace("B", body))
    for before, whole, outer, first, inner, jump, last in itertools.product(
        BEFORE, WHOLE, LOOPS, FIRST, LOOPS, INSIDE, LAST
    ):
        body = inner.replace("X", "j").replace("B", f"if (L(--c) < 2) {jump}")
        body = outer.replace("X", "i").replace("B", f"{first} {body} {last}")
        yield "function", f"{before} {whole.replace('X', 'l: ' + body)}"


def check(group):
    index, group = group
    if not group:
        return []
    source = "".join(f"{kind} f{k}(c) {{ {body} L('end'); }}\n" for k, (kind, body) in enumerate(group))
    source += "async function main() {\n"
    for k in range(len(group)):
        source += (
            f"for (const v of [0, 1, 2, 3]) {{ out = []; fs = []; n = 0; a = 1; let r;"
            f" try {{ r = await run(f{k}, v); }} catch (e) {{ r = 'E' + e; }} print({k}, v, out.join(), r, a, fs.map(f => f()).join()); std.out.flush(); }}\n"
        )
    source += "}\nmain();\n"
    path = work / f"{index}.js"
    path.write_text(directive + HEAD + source)
    made = subprocess.run([qjsc, *options, "-c", "-o", path.with_suffix(".c"), path], capture_output=True)
    if made.returncode:
        # (QuickJS before 2024 cannot compile all of them)
        if len(group) == 1:
            skipped.extend(group)
            return []
        half = len(group) // 2
        return check((f"{index}a", group[:half])) + check((f"{index}b", group[half:]))
    decoded = path.with_suffix(".out.js")
    done = subprocess.run([binary, "-d", path.with_suffix(".c"), "-o", decoded], capture_output=True, text=True)
    if done.returncode:
        raise SystemExit(f"{path.name}: not decompiled: {done.stderr}")
    want = subprocess.run([qjs, "--std", path], capture_output=True, text=True, timeout=60).stdout.splitlines()
    if len(want) != 4 * len(group):
        raise SystemExit(f"{path.name}: the original does not run to its end")
    try:
        got = subprocess.run([qjs, "--std", decoded], capture_output=True, text=True, timeout=5).stdout.splitlines()
    except subprocess.TimeoutExpired as stopped:
        # the function after the last line never ends: the others without it
        k = len((stopped.stdout or b"").splitlines()) // 4
        return [" ".join(group[k])] + check((f"{index}x", group[:k] + group[k + 1 :]))
    if want == got:
        return []
    wrong = {int(line.split()[0]) for line in set(want) - set(got)}
    return [" ".join(group[k]) for k in sorted(wrong)] or [f"group {index}: more output"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("quickjs", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/jarona-decompile"))
    parser.add_argument("--strip", action="store_true", help="compile without debug information")
    args = parser.parse_args()
    qjs, qjsc = (args.quickjs.resolve() / tool for tool in ("qjs", "qjsc"))
    binary = args.binary.resolve()
    options, directive = strip_with(qjsc) if args.strip else ([], "")
    functions = list(bodies())
    skipped = []
    groups = [functions[i : i + PER_FILE] for i in range(0, len(functions), PER_FILE)]
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(4) as pool:
        work = Path(tmp)
        wrong = [body for found in pool.map(check, enumerate(groups)) for body in found]
    for body in wrong:
        print(body)
    print(f"{len(functions)} functions, {len(wrong)} wrong, {len(skipped)} not compiled")
    raise SystemExit(bool(wrong))
