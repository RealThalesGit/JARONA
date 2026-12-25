#!/bin/sh
#
# run-heap.sh - recovery of scripts from a live runtime (--heap).
#
# Each fixture is loaded by qjs, which then sleeps; tools/proc-dump.py
# dumps the process and `jarona-decompile --heap` rebuilds the functions
# still alive.  Every recovered function must have exactly the byte code of
# the matching function in the fixture's .bin (tests/heap_compare.py), and
# the decompiled output must be fully structured.
#
# Fixtures whose code is all top level leave no function alive: skipped.
# With a 32-bit qjs (`make CONFIG_M32=y qjs32` in the QuickJS tree, found as
# QJS_DIR/qjs32) the 32-bit layout is tested too.  Constants, modules
# and `--pid` are tested on processes of their own.
#
# Requirements: QJS_DIR (a QuickJS 2024-01-13 build), python3, Linux.
#
set -u

cd "$(dirname "$0")/.."
FIX=tests/fixtures
BIN=${JARONA_BIN:-target/release/jarona-decompile}
if [ ! -x "$BIN" ]; then
    echo "FATAL: $BIN not built. Run 'cargo build --release' first." >&2
    exit 1
fi
if [ -z "${QJS_DIR:-}" ] || [ ! -x "$QJS_DIR/qjs" ]; then
    echo "FATAL: set QJS_DIR to a QuickJS build directory" >&2
    exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo "FATAL: python3 is required" >&2
    exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
PASS=0
FAIL=0
SKIP=0

# HEAP_COMPILE=1: compile each fixture with $QJS_DIR/qjsc instead of using
# the committed byte code (for other QuickJS releases)
if [ "${HEAP_COMPILE:-0}" = 1 ]; then
    EXTRACT=$TMP/extract_bytecode
    ${CC:-cc} -O2 -o "$EXTRACT" tests/extract_bytecode.c || exit 1
fi

engines="$QJS_DIR/qjs"
[ -x "$QJS_DIR/qjs32" ] && engines="$engines $QJS_DIR/qjs32"

for engine in $engines; do
    echo "engine: $engine"
    for js in "$FIX"/*.js; do
        name=$(basename "$js" .js)
        bin="$FIX/$name.bin"
        [ -f "$bin" ] || continue
        wrap="$TMP/$name.mjs"
        if grep -qE '^(export|import) ' "$js"; then
            load="import \"$PWD/$js\";"
        else
            load="std.loadScript(\"$PWD/$js\");"
        fi
        printf 'import * as std from "std";\nimport * as os from "os";\n%s\nos.sleep(30000);\n' "$load" > "$wrap"
        dump="$TMP/$name.dump"
        if ! python3 -I tools/proc-dump.py "$dump" --delay "${HEAP_DELAY:-1}" -- "$engine" "$wrap" \
            >/dev/null 2>&1; then
            echo "  FAIL: $name (dump)"
            FAIL=$((FAIL + 1))
            continue
        fi
        if ! "$BIN" --heap "$dump" -o "$TMP/$name.heap.dis" 2>"$TMP/$name.err"; then
            echo "  skip: $name (no function left alive)"
            SKIP=$((SKIP + 1))
            continue
        fi
        if ! grep -q "fixtures/$name.js" "$TMP/$name.err"; then
            echo "  skip: $name (no function left alive)"
            SKIP=$((SKIP + 1))
            continue
        fi
        if [ "${HEAP_COMPILE:-0}" = 1 ]; then
            # compare with this release's own byte code
            bin="$TMP/$name.bin"
            if ! (cd tests && "$QJS_DIR/qjsc" -c -o "$TMP/$name.c" "fixtures/$name.js") >/dev/null 2>&1; then
                echo "  skip: $name (qjsc)"
                SKIP=$((SKIP + 1))
                continue
            fi
            "$EXTRACT" "$TMP/$name.c" "$bin" >/dev/null 2>&1
        fi
        "$BIN" "$bin" -o "$TMP/$name.dis"
        res=$(python3 -I tests/heap_compare.py "$TMP/$name.heap.dis" "$TMP/$name.dis" "fixtures/$name.js" 2>"$TMP/$name.cmp")
        ok=$?
        "$BIN" --heap -d "$dump" -o "$TMP/$name.heap.js" 2>/dev/null
        if [ $ok -eq 0 ] && ! grep -qE "unstructured|not readable" "$TMP/$name.heap.js"; then
            set -- $res
            echo "  PASS: $name ($2/$1 functions)"
            PASS=$((PASS + 1))
        else
            echo "  FAIL: $name ($res)"
            sed 's/^/      /' "$TMP/$name.cmp" | head -8
            FAIL=$((FAIL + 1))
        fi
        rm -f "$dump" "$dump.map"
    done

    # constants that are objects in memory
    name="constants"
    cat > "$TMP/constants.mjs" <<'EOF'
import * as os from "os";
globalThis.hook = (x) => [String.raw`a\n${x}b\u{41}`, tag`\unicode ${x}!`, 123456789012345678901234567890n];
os.sleep(30000);
EOF
    python3 -I tools/proc-dump.py "$TMP/$name.dump" --delay "${HEAP_DELAY:-1}" -- "$engine" "$TMP/$name.mjs" \
        >/dev/null 2>&1
    "$BIN" --heap -d "$TMP/$name.dump" -o "$TMP/$name.js" 2>"$TMP/$name.err"
    if grep -qF '[String.raw`a\n${x}b\u{41}`, tag`\unicode ${x}!`, 123456789012345678901234567890n]' "$TMP/$name.js"; then
        echo "  PASS: $name"
        PASS=$((PASS + 1))
    else
        echo "  FAIL: $name"
        grep "hook" "$TMP/$name.js" | sed 's/^/      /'
        FAIL=$((FAIL + 1))
    fi

    # what a module that runs imports and exports
    name="modules"
    printf 'export let one = 1;\nexport function two() { return one; }\n' > "$TMP/lib.mjs"
    cat > "$TMP/modules.mjs" <<'EOF'
import * as os from "os";
import { one, two as second } from "./lib.mjs";
export * from "./lib.mjs";
export let sum = one + second();
export { sum as total };
os.sleep(30000);
EOF
    python3 -I tools/proc-dump.py "$TMP/$name.dump" --delay "${HEAP_DELAY:-1}" -- "$engine" "$TMP/$name.mjs" \
        >/dev/null 2>&1
    "$BIN" --heap -d "$TMP/$name.dump" -o "$TMP/$name.js" 2>"$TMP/$name.err"
    missing=$(grep -v "^export let" "$TMP/$name.mjs" | sed 's/{ sum as/{ sum, sum as/' |
        grep -vxF -f "$TMP/$name.js")
    if [ -z "$missing" ]; then
        echo "  PASS: $name"
        PASS=$((PASS + 1))
    else
        echo "  FAIL: $name: missing"
        echo "$missing" | sed 's/^/      /'
        FAIL=$((FAIL + 1))
    fi

    # --pid: the same from outside, on a process that keeps running (a user
    # namespace gives the right to read it)
    name="--pid"
    cat > "$TMP/pid.sh" <<'EOF'
"$1" "$2/pid.mjs" & p=$!
sleep "${HEAP_DELAY:-1}"
"$3" --pid $p -d --save-dump "$2/pid.dump" -o "$2/pid.js" 2>"$2/pid.err"
sleep 0.1
grep -q "^State:.S" /proc/$p/status && echo runs > "$2/pid.runs"
kill $p
EOF
    printf 'import * as os from "os";\nglobalThis.hook = (a, b) => "kept-" + a * b;\nos.sleep(30000);\n' > "$TMP/pid.mjs"
    rm -f "$TMP/pid.js" "$TMP/pid.runs"
    if ! unshare -r true 2>/dev/null; then
        echo "  skip: $name (no user namespaces)"
        SKIP=$((SKIP + 1))
    elif unshare -r sh "$TMP/pid.sh" "$engine" "$TMP" "$BIN" 2>/dev/null; [ -f "$TMP/pid.runs" ] &&
        grep -q '"kept-" + a \* b' "$TMP/pid.js" &&
        "$BIN" --heap -d "$TMP/pid.dump" 2>/dev/null | cmp -s - "$TMP/pid.js"; then
        echo "  PASS: $name"
        PASS=$((PASS + 1))
    else
        echo "  FAIL: $name"
        sed 's/^/      /' "$TMP/pid.err" | head -8
        FAIL=$((FAIL + 1))
    fi
done

echo
echo "============================================"
echo "Heap: $PASS passed, $FAIL failed, $SKIP skipped"
echo "============================================"
[ "$FAIL" -eq 0 ]
