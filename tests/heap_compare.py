"""Check that every function recovered by --heap has exactly the byte code
of a function of the serialised program (disassembly listings compared
instruction by instruction, atoms by name).

usage: heap_compare.py HEAP.dis SERIALISED.dis SOURCE-SUFFIX
prints `<recovered> <matched>` and exits 1 on a mismatch."""

import re
import sys


def blocks(path, source=None):
    out, cur, keep = [], None, source is None
    for line in open(path, encoding="utf-8", errors="replace"):
        if source is not None and line.startswith("; ===== #"):
            keep = source in line.split(":", 1)[1]
        if not keep:
            continue
        if re.match(r"\s*; ===== Function #", line):
            cur = []
        elif re.match(r"\s*; ===== End Function", line):
            if cur is not None:
                out.append("\n".join(cur))
            cur = None
        elif cur is not None and re.match(r"\s*\[0x[0-9A-F]{4}\]", line):
            # constant pool entries are numbered across the whole program
            cur.append(re.sub(r"c\[\d+\]", "c[]", line.strip()))
    return out


heap_dis, ser_dis, source = sys.argv[1:4]
ser = set(blocks(ser_dis))
heap = [b for b in blocks(heap_dis, source)]
# the synthetic top level of a script whose own was freed
def synthetic(b):
    ops = [l.split()[1] for l in b.split("\n")]
    return ops[-1] == "return_undef" and all(o in ("fclosure", "put_var") for o in ops[:-1])


heap = [b for b in heap if not synthetic(b)]
bad = [b for b in heap if b not in ser]
print(len(heap), len(heap) - len(bad))
for b in bad[:1]:
    print("first mismatch:\n" + b[:600], file=sys.stderr)
sys.exit(1 if bad else 0)
