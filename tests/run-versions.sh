#!/bin/sh
#
# run-versions.sh - behavioural round trip against any QuickJS release.
#
# For every QuickJS build directory given (each holding qjs and qjsc), every
# fixture is compiled with that release's qjsc, decompiled, and the
# reconstructed source must print the same as the original under that
# release's qjs.  This covers byte code formats the committed fixtures do
# not (QuickJS 2025-04-26, 2025-09-13, 2026-06-04 ...).
#
# Usage:
#   tests/run-versions.sh /path/to/quickjs-2025-09-13 /path/to/quickjs-2026-06-04
#   STRIP=1 tests/run-versions.sh ...    without debug information (no local names)
#
set -u

cd "$(dirname "$0")/.."
FIX=tests/fixtures
BIN=${JARONA_BIN:-target/release/jarona-decompile}

if [ ! -x "$BIN" ]; then
    echo "FATAL: $BIN not built. Run 'cargo build --release' first." >&2
    exit 1
fi
if [ $# -eq 0 ]; then
    echo "usage: $0 QUICKJS_DIR..." >&2
    exit 2
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

# the C extractor turns a qjsc -c file into the bare byte code
EXTRACT=$TMP/extract_bytecode
${CC:-cc} -O2 -o "$EXTRACT" tests/extract_bytecode.c || exit 1

# source positions in stack traces depend on the layout only
# (and without debug information there are none, nor variable names)
strip_pos() {
    printf '%s\n' "$1" | sed -E '/^[[:space:]]+at /s/:[0-9]+(:[0-9]+)?\)$/)/' |
        if [ -n "${STRIP:-}" ]; then
            sed -E '/^[[:space:]]+at /d; s/(ReferenceError: ).* is not initialized/\1not initialized/'
        else
            cat
        fi
}

compile_error() {
    if grep -q 'SyntaxError:' "$w/qjsc.err"; then
        SKIP=$((SKIP + 1))
    else
        echo "FAIL: $name - qjsc failed: $(head -1 "$w/qjsc.err")"
        FAIL=$((FAIL + 1))
    fi
}

TOTAL_FAIL=0
for dir in "$@"; do
    QJS=$dir/qjs
    QJSC=$dir/qjsc
    if [ ! -x "$QJS" ] || [ ! -x "$QJSC" ]; then
        echo "FATAL: no qjs/qjsc in $dir" >&2
        exit 1
    fi
    PASS=0
    FAIL=0
    SKIP=0
    # QuickJS 2025 replaced the directive by an option of qjsc
    sflag=""
    directive=""
    if [ -n "${STRIP:-}" ]; then
        if "$QJSC" -h 2>&1 | grep -qE '^-s '; then sflag=-s; else directive='"use strip";'; fi
    fi
    echo "== $(basename "$dir")${STRIP:+, stripped}"
    # Keep generated modules and bytecode isolated between compilers.
    work=$(mktemp -d "$TMP/build.XXXXXX") || exit 1
    for js in "$FIX"/*.js tests/compat/quickjs-legacy.js; do
        name=$(basename "$js" .js)
        is_module=0
        mflag=""
        if grep -qE '^[[:space:]]*(export|import)[[:space:]]' "$js"; then
            is_module=1
            mflag=--module
        fi
        w=$work/$name
        mkdir -p "$w"
        { printf %s "$directive" && cat "$js"; } >"$w/$name.js"
        # qjsc -c writes the byte code as a C array; the module flag keeps
        # imports and exports
        if ! (cd "$w" && "$QJSC" $sflag -c $( [ $is_module = 1 ] && echo -m ) -o "$name.c" "$name.js") >"$w/qjsc.err" 2>&1; then
            compile_error
            continue
        fi
        "$EXTRACT" "$w/$name.c" "$w/$name.bin" >/dev/null 2>&1 || exit 1
        # same file name, so that stack traces in the output match
        mkdir -p "$w/dec"
        if ! "$BIN" -d "$w/$name.bin" >"$w/dec/$name.js" 2>"$w/err"; then
            echo "FAIL: $name - decompiler error: $(head -1 "$w/err")"
            FAIL=$((FAIL + 1))
            continue
        fi
        expected=$(cd "$w" && timeout 20 "$QJS" $mflag "$name.js" 2>&1; echo "exit=$?")
        actual=$(cd "$w/dec" && timeout 20 "$QJS" $mflag "$name.js" 2>&1; echo "exit=$?")
        expected=$(strip_pos "$expected")
        actual=$(strip_pos "$actual")
        if [ "$expected" = "$actual" ]; then
            PASS=$((PASS + 1))
        else
            echo "FAIL: $name - behaviour differs"
            printf "%s\n" "$expected" >"$w/expected"
            printf '%s\n' "$actual" >"$w/actual"
            diff "$w/expected" "$w/actual" | head -${DIFF_LINES:-6} | sed 's/^/      /'
            FAIL=$((FAIL + 1))
        fi
    done
    # multi-module projects: one blob per module, split back into files
    for mdir in tests/modules/*/; do
        name=$(basename "$mdir")
        [ -f "$mdir/main.js" ] || continue
        w=$work/mod-$name
        mkdir -p "$w/orig" "$w/src"
        cp "$mdir"/*.js "$w/orig/"
        if ! (cd "$w/orig" && "$QJSC" $sflag -m -c -o main.c main.js) >"$w/qjsc.err" 2>&1; then
            compile_error
            continue
        fi
        "$EXTRACT" "$w/orig/main.c" "$w/main.bin" >/dev/null 2>&1 || exit 1
        rm -f "$w/orig/main.c"
        if ! "$BIN" -d "$w/main.bin" >"$w/dec.js" 2>"$w/err" ||
            ! awk -v outdir="$w/src" -f tests/split_modules.awk "$w/dec.js"; then
            echo "FAIL: module project $name - decompiler error: $(head -1 "$w/err")"
            FAIL=$((FAIL + 1))
            continue
        fi
        expected=$(cd "$w/orig" && timeout 20 "$QJS" --module main.js 2>&1; echo "exit=$?")
        actual=$(cd "$w/src" && timeout 20 "$QJS" --module main.js 2>&1; echo "exit=$?")
        expected=$(strip_pos "$expected")
        actual=$(strip_pos "$actual")
        if [ "$expected" = "$actual" ]; then
            PASS=$((PASS + 1))
        else
            echo "FAIL: module project $name - behaviour differs"
            printf '%s\n' "$expected" >"$w/expected"
            printf '%s\n' "$actual" >"$w/actual"
            diff "$w/expected" "$w/actual" | head -${DIFF_LINES:-6} | sed 's/^/      /'
            FAIL=$((FAIL + 1))
        fi
    done
    echo "   $PASS passed, $FAIL failed, $SKIP skipped"
    TOTAL_FAIL=$((TOTAL_FAIL + FAIL))
done
[ "$TOTAL_FAIL" -eq 0 ]
