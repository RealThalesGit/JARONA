"""Every combination of an expression with effects and the place it is used in.

    python3 tests/effects.py /path/to/quickjs [--strip]

Each one is compiled, decompiled and run: everything must be evaluated once
and in the order of the original.
"""
import argparse
import itertools
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from strip import strip_with

# (every call is logged; `c` is the argument, `v` a local variable)
VALUES = [
    "L(c)", "c++", "--v", "v = L(2)", "v += L(1)", "o.k", "o[K()]", "o.k++", "--o[K()]", "O().k = L(3)",
    "o[K()] = c", "o[K()] += L(1)", "O().k -= c", "O()[K()] *= L(2)", "a[v++] |= 4", "o.z ??= L(5)",
    "O()[K()] ||= L(6)", "O().k &&= L(7)", "c && L(8)", "L(c) || v", "O()?.k", "O().n?.[K()]", "O().f(L(1))",
    "O()[F()](v)", "o.n?.f(L(1))", "c ? L(1) : L(2)", "L(c) ? v++ : o.k++", "(L(1), v)", "[L(1), ...a, v++]",
    "{ [K()]: L(1), v }", "`${L(1)}-${v++}`", "typeof L(1)", "!L(c)", "L(1) + L(2) * v", "L(c) > v-- === !c",
    "[v, c] = [c, v]", "({ k: v, [K()]: c } = O())", "delete O()[K()]", "new C(L(1)).k", "(x => x + v++)(L(2))",
    "K() in O()", "v++ + v", "c ?? L(9)", "O().n ?? L(9)",
    "O().f?.(L(1))", "o?.[K()]", "a?.at(v++)", "O()?.f.call(o, L(2))", "delete O()?.k", "c?.k ?? L(6)",
]
PLACES = [
    "X;", "return X;", "L(X);", "let w = X; L(w, v);", "v = X;", "v += X;", "o[K()] = X;", "o[K()] += X;",
    "O().k = X;", "O()[K()] -= X;", "L(v, X, v);", "O().f(X);", "O()[F()](X, c);", "if (X) L(1); else L(2);",
    "while (X) { L(1); if (++n > 2) break; }", "do { L(1); } while (++n < 3 && (X));", "for (; ++n < 3; X) L(v);",
    "for (const e of [X, 1]) L(e);", "switch (X) { case 2: L(2); case L(3): L(3); break; default: L(4); }",
    "switch (c) { case X: L(1); break; default: L(2); }", "return L(0) + (X);", "return (X) + L(0);", "return L(0) && (X);",
    "return (X) || L(0);", "return (X) ?? L(0);", "return (X) ? L(1) : v;", "return c ? X : v;", "throw X;",
    "try { L(X); } finally { L(v); }", "const { k = X, ...r } = o; L(k, r);", "const [p = X, q = v] = []; L(p, q);",
    "return [v, X, v];", "return { a: v, b: X, [K()]: v };", "return `${v}${X}`;", "o.k = v = X;", "L(o.k = X);",
    "return !(X);", "return (X) === v;", "a[X] = L(1);", "const w = () => X; return w();", "return O()[X];",
    "if (c && (X) && L(1)) return v;", "if (c || (X)) return v;",
    "return new (class { p = X; q = v; })();", "return new (class extends C { p = X; q = v; })(c);",
    "class D { static p = X; static q = v; } return [D.p, D.q];", "return ((x, y = X, z = v) => [y, z])(c);",
]
HEAD = """var out = [], n = 0, o, a, c0 = 0;
function show(x) { try { return typeof x === "function" ? "f" : JSON.stringify(x) ?? String(x); } catch (e) { return "cycle"; } }
function L(...x) { if (++c0 > 60) throw "too long"; out.push(x.map(show).join()); return x[0]; }
function K() { L("K"); return "k"; } function F() { L("F"); return "f"; } function O() { L("O"); return o; }
function M() { L("M"); return "m"; }
class C { constructor(x) { this.k = L(x); } }
class P extends C { m(...x) { return L("m", ...x), 3; } get g() { return L("g"); } }
"""
PER_FILE = 200


# two expressions together
PAIRS = [
    "return (X) + (Y);", "return (X) && (Y);", "return (X) || (Y);", "return (X) ?? (Y);", "return (X) ? (Y) : L(0);",
    "return (X) ? L(0) : (Y);", "return [X, Y, v];", "return L(X, Y);", "if ((X) || (Y)) return v; L(0);",
    "if ((X) && !(Y)) return v; L(0);", "o[X] = Y;", "L(X), v = Y;", "return ((X), Y);",
    "try { L(X); if (Y) return v; } finally { L(c); }", "switch (X) { case Y: L(1); default: L(v); }",
    "return (X) < (Y) ? v : c;", "while (X) { if ((Y) || ++n > 2) break; }", "return L((X) ? (Y) : v, c);",
    "return ((X) && (Y)) || v;", "return ((X) || (Y)) && v;", "return `${X}${Y}`;", "o.k = (X) ? (Y) : (X);",
]
# where the code is: `B` is the body
CONTEXTS = [
    "function N(c) { let v = 2; B }",
    # captured variables
    "function N(c) { let v = 2; const both = () => [v, c]; try { B } finally { L(both()); } }",
    "function N(c) { for (let v = 2; v < 3; v += 5) { L(() => v); B } }",
    "function N(c) { return [...(function* () { let v = 2; yield L(v); B })()]; }",
    "function N(c) { return new (class extends P { #p = 1; run(c) { let v = 2; this.#p += v; B } })(1).run(c); }",
    "function N(c, { v = 2 } = {}) { var u = v; B }",
    # a `var` first assigned anywhere
    "function N(c) { var v; B }",
    "function N(c) { if (c) { B } var v = L(c), w = v; return [v, w]; }",
]
# only in a method of a class
METHOD = [
    "super.m(L(1))", "super[K()]", "super[M()](v)", "this.#p++", "this.#p += L(1)", "(L(this).k, this).#p ??= L(2)",
    "super.k += L(1)", "super[K()] = c", "#p in this", "this[M()]?.(L(1))", "--this.#p", "super.m?.(v++)",
]


def wrap(value):
    # an object literal or a pattern needs parentheses anywhere
    return f"({value})" if value[0] == "{" or any(x in value for x in "=,?") else value


def place(value, text):
    return text.replace("X", wrap(value))


def bodies():
    for context in CONTEXTS:
        values = VALUES + (METHOD if "class" in context else [])
        for value, text in itertools.product(values, PLACES):
            yield context.replace("B", place(value, text))
    for (first, second), text in itertools.product(itertools.product(VALUES, VALUES), PAIRS):
        yield CONTEXTS[0].replace("B", place(first, text).replace("Y", wrap(second)))


def halves(index, group):
    half = len(group) // 2
    return check((f"{index}a", group[:half])) + check((f"{index}b", group[half:]))


def check(group):
    index, group = group
    source = "".join(body.replace("N(", f"f{k}(", 1) + "\n" for k, body in enumerate(group))
    for k in range(len(group)):
        source += (
            f"for (const x of [0, 1, 2]) {{ out = []; n = c0 = 0; a = [1, 2, 3]; o = {{ k: 1, z: null, n: null, f: L }};"
            f" let r; try {{ r = f{k}(x); }} catch (e) {{ r = 'E' + e; }}"
            f" print({k}, x, out.join('|').replaceAll('\\n', ' '), show(r), show(o), show(a)); }}\n"
        )
    # (QuickJS 2024 can abort after the last line, before it is written)
    source += "std.out.flush();\n"
    path = work / f"{index}.js"
    path.write_text(directive + HEAD + source)
    made = subprocess.run([qjsc, *options, "-c", "-o", path.with_suffix(".c"), path], capture_output=True, text=True)
    if made.returncode:
        # (older releases do not know every form)
        if len(group) == 1:
            skipped.extend(group)
            return []
        return halves(index, group)
    decoded = path.with_suffix(".out.js")
    subprocess.run([binary, *release, "-d", path.with_suffix(".c"), "-o", decoded], check=True, capture_output=True)
    want = subprocess.run([qjs, "--std", path], capture_output=True, text=True).stdout.splitlines()
    if len(want) != 3 * len(group):
        raise SystemExit(f"{path.name}: the original does not run to its end")
    try:
        got = subprocess.run([qjs, "--std", decoded], capture_output=True, text=True, timeout=20).stdout.splitlines()
    except subprocess.TimeoutExpired:
        got = []
    if not got and len(group) > 1:
        # (one that does not even compile hides the others)
        return halves(index, group)
    wrong = {int(line.split()[0]) for line in set(want) - set(got)}
    return [group[k] for k in sorted(wrong)] or ([f"group {index}: other output"] if want != got else [])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("quickjs", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/jarona-decompile"))
    parser.add_argument("--strip", action="store_true", help="compile without debug information")
    parser.add_argument("--legacy-quickjs", metavar="DATE", help="as for jarona-decompile")
    args = parser.parse_args()
    release = ["--legacy-quickjs", args.legacy_quickjs] if args.legacy_quickjs else []
    qjs, qjsc = (args.quickjs.resolve() / tool for tool in ("qjs", "qjsc"))
    binary = args.binary.resolve()
    options, directive = strip_with(qjsc) if args.strip else ([], "")
    functions = list(bodies())
    skipped = []
    groups = [functions[i : i + PER_FILE] for i in range(0, len(functions), PER_FILE)]
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(4) as pool:
        work = Path(tmp)
        wrong = [body for found in pool.map(check, enumerate(groups)) for body in found]
    for body in wrong[:200]:
        print(body)
    print(f"{len(functions)} functions, {len(wrong)} wrong, {len(skipped)} not compiled")
    raise SystemExit(bool(wrong))
