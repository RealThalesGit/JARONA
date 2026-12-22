#!/usr/bin/env python3
"""Generate src/bytecode/tables.rs from the vendored QuickJS headers.

Sources (all under tools/):
    quickjs-opcode.h     stock QuickJS 2024 opcodes ("vanilla" dialect)
    quickjs-atom.h       built-in atoms of stock QuickJS 2024
    quickjs-2019-12-21-*.h, quickjs-2020-04-12-*.h, quickjs-2020-09-06-*.h
                         stock qjsc builds from bellard.org/quickjs
    quickjs-2023-*.h     QuickJS 2020-11-08 to 2023-12-09
    quickjs-2025-04-26-*.h, quickjs-2025-09-13-*.h, quickjs-2026-06-04-*.h
                         the later releases (byte code versions 4 and 5)
    frida-2026-atom.h    built-in atoms of Frida's 2026 fork (Frida 17.24+)

Frida's fork keeps the temporary (phase 1) opcodes in its opcode space,
which shifts every short opcode up, and adds the built-in atom
"prepareStackTrace" after "stack".

Usage:
    tools/gen_tables.py           regenerate src/bytecode/tables.rs
    tools/gen_tables.py --check   fail if the committed file is out of date
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT = os.path.join(ROOT, "src", "bytecode", "tables.rs")

FRIDA_EXTRA_ATOM_INDEX = 55
FRIDA_EXTRA_ATOM = "prepareStackTrace"


def camel(name):
    return "".join(p[:1].upper() + p[1:] for p in name.split("_"))


def rust_fmt(f):
    """FMT names that are Rust keywords get a trailing underscore."""
    return f + "_" if f in ("const",) else f


def header_lines(path, without):
    """Exclude disabled feature blocks in the vendored headers."""
    depth = 0
    with open(path, encoding="utf-8") as f:
        for line in f:
            if depth:
                depth += int(line.startswith("#if")) - int(line.startswith("#endif"))
                continue
            m = re.match(r"^#ifdef\s+(\w+)", line)
            if m and m.group(1) in without:
                depth = 1
            else:
                yield line


def parse_opcode_header(path, without=()):
    fmts, ops = [], []
    for line in header_lines(path, without):
        m = re.match(r"^FMT\((\w+)\)", line)
        if m:
            fmts.append(m.group(1))
            continue
        m = re.match(r"^DEF\(\s*(\w+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\w+)\s*\)", line)
        if m:
            ops.append((m.group(1), int(m.group(2)), int(m.group(3)),
                        int(m.group(4)), m.group(5)))
    return fmts, ops


def parse_opcode_file_order(path):
    """Every opcode of a header in file order, temporary (`def`) opcodes
    included: the numbering used by Frida's fork."""
    ops = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            m = re.match(r"^\s*(DEF|def)\(\s*(\w+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\w+)\s*\)", line)
            if m:
                ops.append((m.group(2), int(m.group(3)), int(m.group(4)), int(m.group(5)), m.group(6)))
    return ops


def parse_atoms(path, without=()):
    """Atom strings of an atom header; atoms inside `#ifdef X` blocks are
    left out for every X in `without`."""
    atoms = []
    for line in header_lines(path, without):
        m = re.match(r'^DEF\(\s*\w+\s*,\s*"((?:[^"\\]|\\.)*)"\s*\)', line)
        if m:
            atoms.append(m.group(1))
    return atoms


def rust_str(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def generate():
    fmts, vanilla = parse_opcode_header(os.path.join(HERE, "quickjs-opcode.h"))
    # Frida numbers the opcodes in the order of the header
    frida = parse_opcode_file_order(os.path.join(HERE, "quickjs-opcode.h"))
    atoms = parse_atoms(os.path.join(HERE, "quickjs-atom.h"))
    # QuickJS up to 2023-12-09 (different opcode set and fewer atoms)
    _, old_vanilla = parse_opcode_header(os.path.join(HERE, "quickjs-2023-opcode.h"))
    # Frida's fork of that era keeps scope_put_private_field's older (1, 1)
    # stack effect; stock 2023-12-09 changed it to (2, 0).
    old_frida = [(n, size, 1, 1, f) if n == "scope_put_private_field" else (n, size, pop, push, f)
                 for n, size, pop, push, f in parse_opcode_file_order(os.path.join(HERE, "quickjs-2023-opcode.h"))]
    old_atoms = parse_atoms(os.path.join(HERE, "quickjs-2023-atom.h"))
    # Frida's builds of that era leave CONFIG_ATOMICS out.
    old_frida_base = parse_atoms(os.path.join(HERE, "quickjs-2023-atom.h"), without=("CONFIG_ATOMICS",))
    assert len(old_frida_base) == len(old_atoms) - 3
    # Frida's first fork (Frida 14.0 to 14.2.17) used QuickJS 2020-09-06.
    frida_2020_09 = parse_opcode_file_order(os.path.join(HERE, "quickjs-2020-09-06-opcode.h"))
    # later releases: stock numbering, plus the file order of the 2026 set
    # (Frida's numbering, should its 2026 fork keep it)
    new_sets = {}
    for rel in ("2025-04-26", "2025-09-13", "2026-06-04"):
        new_sets[rel] = parse_opcode_header(os.path.join(HERE, f"quickjs-{rel}-opcode.h"))[1]
    frida_2026 = parse_opcode_file_order(os.path.join(HERE, "quickjs-2026-06-04-opcode.h"))
    new_atoms = {rel: parse_atoms(os.path.join(HERE, f"quickjs-{rel}-atom.h")) for rel in new_sets}
    frida_2026_atoms = parse_atoms(os.path.join(HERE, "frida-2026-atom.h"))
    # The 2019 distribution built qjsc separately from qjsbnc.
    legacy = {"2019-12-21": "2019", "2020-04-12": "2020_04", "2020-09-06": "2020_09"}
    for rel in legacy:
        without = ("CONFIG_BIGNUM",) if rel == "2019-12-21" else ()
        new_sets[rel] = parse_opcode_header(os.path.join(HERE, f"quickjs-{rel}-opcode.h"), without)[1]
        new_atoms[rel] = parse_atoms(os.path.join(HERE, f"quickjs-{rel}-atom.h"), without)
    new_sets["2020-01-19"] = parse_opcode_header(os.path.join(HERE, "quickjs-2020-01-19-opcode.h"))[1]
    frida_2020_09_base = parse_atoms(os.path.join(HERE, "quickjs-2020-09-06-atom.h"), without=("CONFIG_ATOMICS",))
    assert len(frida_2020_09_base) == len(new_atoms["2020-09-06"]) - 3

    # `Op` covers every release: the 2024 set first (its numbering), then
    # each opcode of another release that the 2024 set lacks.  An opcode
    # whose operands or stack effect changed gets its own variant (same
    # name, suffix V2, V3...).
    variants = {o[0]: [tuple(o)] for o in vanilla}
    extra = []  # (rust name, op)
    for ops in [old_vanilla] + list(new_sets.values()):
        for o in ops:
            seen = variants.setdefault(o[0], [])
            if tuple(o) in seen:
                continue
            seen.append(tuple(o))
            suffix = "" if len(seen) == 1 else f"V{len(seen)}"
            extra.append((camel(o[0]) + suffix, o))

    out = []
    w = out.append
    w("// GENERATED by tools/gen_tables.py - do not edit by hand.")
    w("//")
    w("// Sources: the QuickJS headers in tools/")
    w("")
    w("/// Operand format of an opcode (`FMT()` in quickjs-opcode.h).")
    w("#[derive(Clone, Copy, Debug, PartialEq, Eq)]")
    w("#[allow(non_camel_case_types)]")
    w("pub enum Fmt {")
    for f in fmts:
        w(f"    {rust_fmt(f)},")
    w("}")
    w("")
    w("/// Static description of one opcode.")
    w("#[derive(Clone, Copy, Debug)]")
    w("pub struct OpInfo {")
    w("    pub name: &'static str,")
    w("    /// Size in bytes, operands included.  0 marks an unused slot.")
    w("    pub size: u8,")
    w("    pub n_pop: u8,")
    w("    pub n_push: u8,")
    w("    pub fmt: Fmt,")
    w("}")
    w("")
    w("const fn op(name: &'static str, size: u8, n_pop: u8, n_push: u8, fmt: Fmt) -> OpInfo {")
    w("    OpInfo { name, size, n_pop, n_push, fmt }")
    w("}")
    w("")
    w("const INVALID: OpInfo = op(\"invalid\", 0, 0, 0, Fmt::none);")
    w("")
    w("/// Opcodes in stock QuickJS numbering.  The decoder maps the opcodes of")
    w("/// every dialect onto these values.")
    w("#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]")
    w("#[allow(non_camel_case_types)]")
    w("#[repr(u16)]")
    w("pub enum Op {")
    for i, (name, *_rest) in enumerate(vanilla):
        w(f"    {camel(name)} = {i},")
    w("    // opcodes of other QuickJS releases only")
    for i, (rust, _o) in enumerate(extra):
        w(f"    {rust} = {len(vanilla) + i},")
    w("}")
    w("")
    w(f"pub const VANILLA_OP_COUNT: usize = {len(vanilla)};")
    w(f"pub const OP_COUNT: usize = {len(vanilla) + len(extra)};")
    w("")
    w("impl Op {")
    w("    /// Opcode for a stock QuickJS opcode byte, if the byte is in use.")
    w("    pub fn from_vanilla(b: u8) -> Option<Op> {")
    w("        if (b as usize) < VANILLA_OP_COUNT {")
    w("            // SAFETY: `Op` is `repr(u16)` with contiguous discriminants")
    w("            // 0..VANILLA_OP_COUNT.")
    w("            Some(unsafe { std::mem::transmute::<u16, Op>(b as u16) })")
    w("        } else {")
    w("            None")
    w("        }")
    w("    }")
    w("")
    w("    pub fn info(self) -> &'static OpInfo {")
    w("        let i = self as usize;")
    w("        if i < VANILLA_OP_COUNT {")
    w("            &VANILLA[i]")
    w("        } else {")
    w("            &EXTRA_OPS[i - VANILLA_OP_COUNT]")
    w("        }")
    w("    }")
    w("")
    w("    /// Opcode with the given QuickJS name (any supported version; the")
    w("    /// first variant when the name has several).")
    w("    pub fn by_name(name: &str) -> Option<Op> {")
    w("        Some(match name {")
    names = set()
    for name, *_rest in vanilla:
        names.add(name)
        w(f"            {rust_str(name)} => Op::{camel(name)},")
    for rust, (name, *_rest) in extra:
        if name not in names:
            names.add(name)
            w(f"            {rust_str(name)} => Op::{rust},")
    w("            _ => return None,")
    w("        })")
    w("    }")
    w("")
    w("    /// Every opcode, for lookups by description.")
    w("    pub fn all() -> impl Iterator<Item = Op> {")
    w("        (0..OP_COUNT as u16).map(|i| {")
    w("            // SAFETY: contiguous discriminants 0..OP_COUNT")
    w("            unsafe { std::mem::transmute::<u16, Op>(i) }")
    w("        })")
    w("    }")
    w("}")
    w("")
    w("/// Opcodes that only exist in other QuickJS releases.")
    # (written the way rustfmt formats it)
    extra_items = [f"op({rust_str(n)}, {sz}, {po}, {pu}, Fmt::{rust_fmt(fm)})" for _r, (n, sz, po, pu, fm) in extra]
    one_line = f"pub static EXTRA_OPS: [OpInfo; {len(extra)}] = [{', '.join(extra_items)}];"
    if len(one_line) <= 120:
        w(one_line)
    else:
        w(f"pub static EXTRA_OPS: [OpInfo; {len(extra)}] = [")
        for it in extra_items:
            w(f"    {it},")
        w("];")
    w("")
    w("/// Stock QuickJS opcode table, indexed by opcode byte.")
    w("pub static VANILLA: [OpInfo; 256] = [")
    for i in range(256):
        if i < len(vanilla):
            name, size, pop, push, fmt = vanilla[i]
            w(f"    /* 0x{i:02X} */ op({rust_str(name)}, {size}, {pop}, {push}, Fmt::{rust_fmt(fmt)}),")
        else:
            w(f"    /* 0x{i:02X} */ INVALID,")
    w("];")
    w("")
    def table(rust_name, doc, ops):
        n = max(256, len(ops))
        w(f"/// {doc}")
        w(f"pub static {rust_name}: [OpInfo; {n}] = [")
        for i in range(n):
            if i < len(ops):
                name, size, pop, push, fmt = ops[i]
                w(f"    /* 0x{i:02X} */ op({rust_str(name)}, {size}, {pop}, {push}, Fmt::{rust_fmt(fmt)}),")
            else:
                w(f"    /* 0x{i:02X} */ INVALID,")
        w("];")
        w("")
    table("FRIDA", "Opcode table of Frida's QuickJS fork, indexed by opcode number.", frida)
    table("OLD_VANILLA", "Opcode table of stock QuickJS up to 2023-12-09.", old_vanilla)
    table("OLD_FRIDA", "Opcode table of Frida's fork of QuickJS up to 2023-12-09.", old_frida)
    table("FRIDA_2020_09", "Opcode table of Frida's 2020-09 fork (Frida 14.0 to 14.2.17).", frida_2020_09)
    table("V2025_04", "Opcode table of QuickJS 2025-04-26 (byte code version 4).", new_sets["2025-04-26"])
    table("V2025_09", "Opcode table of QuickJS 2025-09-13 (byte code version 5).", new_sets["2025-09-13"])
    table("V2026", "Opcode table of QuickJS 2026-06-04 (byte code version 5).", new_sets["2026-06-04"])
    table("FRIDA_2026", "File order of the QuickJS 2026-06-04 opcodes (temporary ones included).", frida_2026)
    for rel, suffix in legacy.items():
        table(f"V{suffix}", f"Opcode table of QuickJS {rel}.", new_sets[rel])
    table("V2020_01", "Opcode table of QuickJS 2020-01-19.", new_sets["2020-01-19"])
    w("/// Built-in atoms of stock QuickJS; index 0 is JS_ATOM_NULL.")
    w(f"pub static ATOMS_VANILLA: [&str; {len(atoms) + 1}] = [")
    w('    "",')
    for a in atoms:
        w(f"    {rust_str(a)},")
    w("];")
    w("")
    frida_atoms = list(atoms)
    frida_atoms.insert(FRIDA_EXTRA_ATOM_INDEX - 1, FRIDA_EXTRA_ATOM)
    w("/// Built-in atoms of Frida's fork (adds \"prepareStackTrace\" at 55).")
    w(f"pub static ATOMS_FRIDA: [&str; {len(frida_atoms) + 1}] = [")
    w('    "",')
    for a in frida_atoms:
        w(f"    {rust_str(a)},")
    w("];")
    w("")
    # Frida inserts its atom after the same atom in every version.
    anchor = atoms[FRIDA_EXTRA_ATOM_INDEX - 2]
    old_frida_atoms = list(old_frida_base)
    old_frida_atoms.insert(old_frida_base.index(anchor) + 1, FRIDA_EXTRA_ATOM)
    frida_2020_09_atoms = list(frida_2020_09_base)
    frida_2020_09_atoms.insert(frida_2020_09_base.index(anchor) + 1, FRIDA_EXTRA_ATOM)
    assert frida_2020_09_atoms.index(FRIDA_EXTRA_ATOM) == old_frida_atoms.index(FRIDA_EXTRA_ATOM) == 53
    k = frida_2026_atoms.index(FRIDA_EXTRA_ATOM)
    assert frida_2026_atoms == new_atoms["2026-06-04"][:k] + [FRIDA_EXTRA_ATOM] + new_atoms["2026-06-04"][k:]
    for rust_name, doc, lst in (
        ("ATOMS_OLD_VANILLA", "Built-in atoms of stock QuickJS up to 2023-12-09.", old_atoms),
        ("ATOMS_OLD_FRIDA", "Built-in atoms of Frida's fork up to 2023-12-09 (no CONFIG_ATOMICS).",
         old_frida_atoms),
        ("ATOMS_FRIDA_2020_09", "Built-in atoms of Frida's 2020-09 fork (Frida 14.0 to 14.2.17, no CONFIG_ATOMICS).",
         frida_2020_09_atoms),
        ("ATOMS_2025_04", "Built-in atoms of QuickJS 2025-04-26.", new_atoms["2025-04-26"]),
        ("ATOMS_2025_09", "Built-in atoms of QuickJS 2025-09-13.", new_atoms["2025-09-13"]),
        ("ATOMS_2026", "Built-in atoms of QuickJS 2026-06-04.", new_atoms["2026-06-04"]),
        ("ATOMS_FRIDA_2026", "Built-in atoms of Frida's 2026 fork (Frida 17.24 and later).", frida_2026_atoms),
        *((f"ATOMS_{suffix}", f"Built-in atoms of QuickJS {rel}.", new_atoms[rel])
          for rel, suffix in legacy.items()),
    ):
        w(f"/// {doc}")
        w(f"pub static {rust_name}: [&str; {len(lst) + 1}] = [")
        w('    "",')
        for a in lst:
            w(f"    {rust_str(a)},")
        w("];")
        w("")
    return "\n".join(out)


def main():
    text = generate()
    if "--check" in sys.argv[1:]:
        try:
            with open(OUT, encoding="utf-8") as f:
                current = f.read()
        except FileNotFoundError:
            current = None
        if current != text:
            print("gen_tables.py: src/bytecode/tables.rs is out of date; "
                  "run tools/gen_tables.py", file=sys.stderr)
            return 1
        print("gen_tables.py: tables are up to date")
        return 0
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8") as f:
        f.write(text)
    print(f"wrote {os.path.relpath(OUT, ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
