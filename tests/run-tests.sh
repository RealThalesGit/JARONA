#!/bin/sh
# run-tests.sh — regression test runner for jarona-decompile.
# Runs every .bin fixture in tests/fixtures through every output mode
# and verifies no crashes and non-trivial output.
set -e
cd "$(dirname "$0")/.."

# The Rust build puts the binary in target/release; JARONA_BIN overrides.
BIN=${JARONA_BIN:-target/release/jarona-decompile}
[ -x "$BIN" ] || BIN=./jarona-decompile
FIX=tests/fixtures
PASS=0
FAIL=0

if [ ! -x "$BIN" ]; then
    echo "FATAL: $BIN not built. Run 'cargo build --release' first." >&2
    exit 1
fi

if [ ! -d "$FIX" ] || [ -z "$(ls "$FIX"/*.bin 2>/dev/null)" ]; then
    echo "FATAL: no .bin fixtures in $FIX. Run 'tests/make-fixtures.sh' first." >&2
    exit 1
fi

out=$(mktemp)
trap 'rm -f "$out"' EXIT
for f in "$FIX"/*.bin; do
    name=$(basename "$f" .bin)
    for mode in "" "-d" "-j" "--hex" "-s -a" "--vanilla -d"; do
        "$BIN" $mode "$f" >"$out" 2>/dev/null || {
            echo "FAIL: $name [$mode] — non-zero exit"
            FAIL=$((FAIL + 1)); continue
        }
        n=$(wc -c <"$out")
        if [ "$n" -lt 10 ]; then
            echo "FAIL: $name [$mode] — suspiciously short output ($n bytes)"
            FAIL=$((FAIL + 1)); continue
        fi
        PASS=$((PASS + 1))
    done
done

echo "============================================"
echo "Tests: $PASS passed, $FAIL failed"
echo "============================================"
[ "$FAIL" -eq 0 ]
