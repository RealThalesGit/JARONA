#!/usr/bin/env python3
"""
xz.py :walk an .xz file the way jarona's xz.rs `stream()` does

Usage: python3 xz.py file.xz
"""
import struct
import sys

MAGIC = b"\xfd7zXZ\x00"

def crc32(data: bytes) -> int:
    # 0xEDB88320
    import zlib
    return zlib.crc32(data) & 0xFFFFFFFF

def vli(b: bytes, pos: int):
    v = 0
    for k in range(9):
        if pos >= len(b):
            raise ValueError("truncated vli")
        x = b[pos]; pos += 1
        v |= (x & 0x7F) << (7 * k)
        if not (x & 0x80):
            return v, pos
    raise ValueError("bad vli")

def probe(path: str) -> int:
    data = open(path, "rb").read()
    pos = 0
    problems = []

    if data[:6] != MAGIC:
        print("not an .xz file"); return 1
    flags = data[6:8]
    check = flags[1] & 0xF
    check_size = {0: 0, 1: 4, 4: 8, 10: 32}.get(check)
    print(f"stream header: flags={flags.hex()} check={check} (size={check_size})")
    if check_size is None:
        problems.append(f"unknown check type {check}")
    if crc32(data[6:8]) != struct.unpack("<I", data[8:12])[0]:
        problems.append("damaged header CRC32")
    pos = 12

    blocks = 0
    while True:
        size_byte = data[pos]
        if size_byte == 0:
            break
        hsize = (size_byte + 1) * 4
        h = data[pos:pos + hsize]
        if crc32(h[:-4]) != struct.unpack("<I", h[-4:])[0]:
            problems.append(f"block {blocks}: damaged header CRC32")
        bflags = h[1]
        p = 2
        if bflags & 0x40:
            _, p = vli(h, p)          # compressed size
        if bflags & 0x80:
            unpacked, p = vli(h, p)   # unpacked size
        else:
            unpacked = None
        nfilters = (bflags & 3) + 1
        ids = []
        dict_prop = None
        for _ in range(nfilters):
            fid, p = vli(h, p)
            n, p = vli(h, p)
            if fid != 0x21 or n != 1 or nfilters != 1:
                problems.append(f"block {blocks}: filter id=0x{fid:x} n={n} count={nfilters} (jarona wants LZMA2 only)")
            dict_prop = h[p] if p < len(h) else None
            p += n
        if dict_prop is not None and dict_prop > 40:
            problems.append(f"block {blocks}: dict prop {dict_prop} > 40")
        print(f"block {blocks}: hsize={hsize} flags=0x{bflags:02x} filters={nfilters} "
              f"dict={dict_prop} unpacked={unpacked}")

        # we cant decode LZMA here
        if bflags & 0x40:
            comp, _ = vli(h, 2)
            pos += hsize + comp
            while pos % 4:
                pos += 1
            pos += check_size or 0
            blocks += 1
        else:
            print("  (no compressed-size field; stopping block walk here)")
            break

    # index
    if pos < len(data) and data[pos] == 0:
        index_start = pos
        pos += 1
        records, pos = vli(data, pos)
        print(f"index: records={records} blocks_seen={blocks}")
        if records != blocks:
            problems.append(f"index records {records} != blocks {blocks}")
        for _ in range(records):
            _, pos = vli(data, pos)
            _, pos = vli(data, pos)
        while (pos - index_start) % 4:
            pos += 1
        n = pos - index_start
        if crc32(data[index_start:pos]) != struct.unpack("<I", data[pos:pos+4])[0]:
            problems.append("damaged index CRC32")
        pos += 4
        footer = data[pos:pos+12]
        backward = (struct.unpack("<I", footer[4:8])[0] + 1) * 4
        print(f"footer: backward={backward} magic={footer[10:12]!r} flags={footer[8:10].hex()}")
        if footer[10:12] != b"YZ":
            problems.append("bad footer magic broski")
        if footer[8:10] != flags:
            problems.append("footer flags != header flags")
        if backward != n + 4:
            problems.append(f"backward size {backward} != index size {n+4}")
    else:
        problems.append("no index found")

    if problems:
        print("\njarona would reject:")
        for p in problems:
            print("  -", p)
        return 1
    print("\njarona would accept this stream (framing-wise).")
    return 0

if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(__doc__); sys.exit(2)
    sys.exit(probe(sys.argv[1]))