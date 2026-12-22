"""Compare JARONA JSON disassemblies without running the input scripts."""
import argparse
from collections import Counter
from difflib import SequenceMatcher
from itertools import zip_longest
import json
from pathlib import Path
import re
import subprocess
import tempfile


SHORT = re.compile(r"((?:get|put|set)_(?:arg|loc|var_ref)|call)([0-3])$")
WIDTH = re.compile(r"(goto|if_true|if_false|fclosure|push_const|get_loc|set_loc|put_loc)8$|^(goto)16$")
CHILD = re.compile(r"_function_(\d+)$")


def disassemble(binary, path):
    result = subprocess.run([binary, "-j", path.resolve()], check=True, stdout=subprocess.PIPE, timeout=90)
    return json.loads(result.stdout)["blobs"]


def recompile(binary, compiler, path, blobs):
    """Keep separate entry points, including concatenated Frida scripts."""
    if any(b["type"] not in ("module", "script") or b.get("requires") for b in blobs):
        raise ValueError("external dependencies or non-script input: use --against")
    js = subprocess.check_output([binary, "-d", path.resolve()], timeout=90)
    parts = [js]
    if len(blobs) > 1:
        if any(b["type"] != "script" for b in blobs):
            raise ValueError("multiple modules: use --against")
        parts = re.split(rb"(?m)^/\* ===== Script \d+ ===== \*/\n", js)[1:]
        if len(parts) != len(blobs):
            raise ValueError("ambiguous script boundaries")
    result = []
    with tempfile.TemporaryDirectory() as tmp:
        for blob, src in zip(blobs, parts):
            (Path(tmp) / "input.js").write_bytes(src)
            mode = ["-m"] if blob["type"] == "module" else []
            subprocess.run([compiler, "-c", *mode, "-o", "out.c", "input.js"],
                           cwd=tmp, check=True, timeout=90)
            result.extend(disassemble(binary, Path(tmp) / "out.c"))
    return result


def children(f, table):
    return [table[int(m[1])] for c in f["cpool"] if (m := CHILD.fullmatch(c["value"]))]


def similarity(a, b):
    """How likely two sibling functions are the same one after a round trip."""
    score = 0
    if a["name"] and a["name"] == b["name"]:
        score += 1000
    if a["kind"] == b["kind"]:
        score += 50
    if a["arg_count"] == b["arg_count"]:
        score += 200
    left = [x["op"] for x in a["bytecode"]]
    right = [x["op"] for x in b["bytecode"]]
    score += 100 * SequenceMatcher(None, left, right).ratio()
    if left == right:
        score += 300
    pool_a = [c["value"] for c in a["cpool"] if not CHILD.fullmatch(c["value"])]
    pool_b = [c["value"] for c in b["cpool"] if not CHILD.fullmatch(c["value"])]
    # obfuscated siblings often differ only in these
    if len(a["cpool"]) - len(pool_a) == len(b["cpool"]) - len(pool_b):
        score += 200
    left, right = ([x["operand"] for x in f["bytecode"] if isinstance(x.get("operand"), (int, str))] for f in (a, b))
    score += 100 * SequenceMatcher(None, left, right).ratio()
    if pool_a == pool_b:
        score += 300
    else:
        score += 100 * SequenceMatcher(None, pool_a, pool_b).ratio()
    return score


def match_siblings(kids, reference):
    """Pair rebuilt children with the original ones: order is not reliable,
    because the decompiler emits hoisted functions in source order."""
    pairs = {}
    candidates = sorted(
        ((similarity(kid, ref), i, j) for i, kid in enumerate(kids) for j, ref in enumerate(reference)),
        reverse=True,
    )
    used_kids, used_refs = set(), set()
    for _, i, j in candidates:
        if i in used_kids or j in used_refs:
            continue
        pairs[i] = j
        used_kids.add(i)
        used_refs.add(j)
    return pairs


def functions(blob, original=None):
    """Address functions by their path in the call tree.  Rebuilt functions
    are matched to the original siblings, so moved hoisted functions keep
    the same path and are compared instead of looking added or missing."""
    table = {f["index"]: f for f in blob["functions"]}
    table_ref = {f["index"]: f for f in original["functions"]} if original else {}
    paths = {}
    if table:
        todo = [("root", blob["functions"][-1], original["functions"][-1] if original else None)]
        while todo:
            path, f, ref = todo.pop()
            paths[path] = f
            kids = children(f, table)
            if ref is None:
                todo.extend((f"{path}/{n}", kid, None) for n, kid in enumerate(kids))
                continue
            ref_kids = children(ref, table_ref)
            pairs = match_siblings(kids, ref_kids)
            for n, kid in enumerate(kids):
                j = pairs.get(n)
                todo.append((f"{path}/added{n}" if j is None else f"{path}/{j}", kid,
                             None if j is None else ref_kids[j]))
            for j in range(len(ref_kids)):
                paths.setdefault(f"{path}/{j}", None)
    if len([f for f in paths.values() if f is not None]) != len(table):
        raise ValueError("incomplete function tree")
    return paths


def normalize(f):
    code = f["bytecode"]
    positions = {x["pc"]: i for i, x in enumerate(code)}
    positions[f["bytecode_len"]] = len(code)
    pool = {}
    child = 0
    for c in f["cpool"]:
        if CHILD.fullmatch(c["value"]):
            pool[c["idx"]] = ("child", child)
            child += 1
        else:
            pool[c["idx"]] = ("literal", c["value"])
    rows = []
    for x in code:
        op = x["op"]
        args = {k: v for k, v in x.items() if k not in ("pc", "size", "op", "push", "pop")}
        if op in ("<invalid>", "<truncated>") or "invalid_target" in args:
            raise ValueError(f"invalid instruction at {x['pc']}")
        if "target" in args:
            if args["target"] not in positions:
                raise ValueError(f"jump into operand at {x['pc']}")
            args["target"] = positions[args["target"]]
        if "cpool_idx" in args:
            args["constant"] = pool[args.pop("cpool_idx")]
        if m := SHORT.fullmatch(op):
            op = m[1]
            args["nargs" if op == "call" else "operand"] = int(m[2])
        elif m := WIDTH.fullmatch(op):
            op = m[1] or m[2]
        elif op in ("push_i8", "push_i16"):
            op = "push_i32"
        elif op == "push_minus1" or re.fullmatch(r"push_[0-7]", op):
            args["operand"] = -1 if op == "push_minus1" else int(op[-1])
            op = "push_i32"
        rows.append((op, args))
    return rows, list(pool.values())


def compare_function(a, b):
    left, pool_a = normalize(a)
    right, pool_b = normalize(b)
    fields = ["name", "kind", "arg_count", "defined_arg_count", "var_count", "js_mode",
              "stack_size", "closure_vars", "vardefs"]
    changes = [key for key in fields if a[key] != b[key]]
    if any(a["flags"][k] != b["flags"][k] for k in a["flags"] if k != "has_debug"):
        changes.append("flags")
    if pool_a != pool_b:
        changes.append("constant_pool")
    detail = {"original": a["index"], "rebuilt": b["index"], "changes": changes}
    if left != right:
        changes.append("instructions")
        if [op for op, _ in left] != [op for op, _ in right]:
            changes.append("opcode_sequence")
        if [(i, x["target"]) for i, (_, x) in enumerate(left) if "target" in x] != [
                (i, x["target"]) for i, (_, x) in enumerate(right) if "target" in x]:
            changes.append("jump_layout")
        i = next(i for i, (x, y) in enumerate(zip_longest(left, right)) if x != y)
        detail["first_difference"] = [
            {"pc": f["bytecode"][i]["pc"], "op": f["bytecode"][i]["op"]}
            if i < len(f["bytecode"]) else None for f in (a, b)
        ]
    return detail


def compare(original, rebuilt):
    counts = Counter()
    differences = []
    for n, (a, b) in enumerate(zip_longest(original, rebuilt, fillvalue={"functions": []})):
        keys = (a.keys() | b.keys()) - {"name", "functions"}
        changed = sorted(k for k in keys if a.get(k) != b.get(k))
        if changed:
            differences.append({"block": n, "metadata": changed})
            counts["block_metadata"] += 1
        left, right = functions(a), functions(b, a)
        counts["original"] += len(left)
        counts["rebuilt"] += len(right)
        for path in sorted(left.keys() | right.keys()):
            before, after = left.get(path), right.get(path)
            if before is None or after is None:
                detail = {"changes": ["added" if before is None else "missing"]}
            else:
                detail = compare_function(before, after)
                counts["paired"] += 1
                if "instructions" not in detail["changes"]:
                    counts["same_instructions"] += 1
                if not detail["changes"]:
                    counts["same_structure"] += 1
                    continue
            counts.update(detail["changes"])
            differences.append({"block": n, "path": path, **detail})
    return {"counts": dict(counts), "differences": differences}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/jarona-decompile"))
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--against", type=Path, help="second bytecode file or qjsc C array")
    mode.add_argument("--qjsc", type=Path, help="trusted compiler for a static round trip")
    args = parser.parse_args()
    before = disassemble(args.binary, args.input)
    after = (disassemble(args.binary, args.against) if args.against
             else recompile(args.binary, args.qjsc.resolve(), args.input, before))
    print(json.dumps(compare(before, after), indent=2))
