// conditions whose short circuits skip the shared test of a value
let calls = [];
const g = (v) => (calls.push(v), v);
const values = [null, 0, 1, "s"];

const tests = {
  ternary(a, b, c, d) { if (a ? (b && c) : d) return 1; return 2; },
  ternaryGroup(a, b, c, d) { if (a ? (g(b) && (c || g(d))) : d) { g("then"); } else { g("else"); } return 3; },
  ternaryNested(a, b, c, d) { if (a ? (b ? (c && d) : g(c)) : (b || d)) return 1; return 2; },
  ternaryValue(a, b, c, d) { return (a ? (g(b) && 6) : c) ? "yes" : "no"; },
  ternaryLoop(a, b, c, d) { let n = 0; while (a ? (b && n < 2) : c) { if (n++ > 3) break; } return n; },
  ternaryContinue(a, b, c, d) { let n = 0; for (const q of [1, 2]) { if (a ? b : (c && d)) continue; n += q; } return n; },
  nullishOr(a, b, c, d) { if (g(a) ?? (g(b) || g(c))) return 1; return 2; },
  nullishAnd(a, b, c, d) { if (a && (g(b) ?? (c && g(d)))) { g("then"); } else { g("else"); } return 3; },
  nullishThen(a, b, c, d) { if ((g(a) ?? (b || c)) && d) { g("then"); } else { g("else"); } return 3; },
  nullishLast(a, b, c, d) { if (a || ((g(b) ?? c) && d)) return 1; return 2; },
  constant(a, b, c, d) { if (g(a) ?? (0 && c)) return 1; if (a ? (b && (6 ?? c)) : d) return 2; return 3; },
  statements(a, b, c, d) {
    let z;
    if (a || ((z = g(b), z) && c)) g("one");
    if ((z = g(a), z) || ((z = g(b), z) && (z = g(c), z))) g("two");
    if (a && ((z = g(b), z) || c)) { g("three"); } else { g("four"); }
    return z;
  },
  // two calls that look the same are two calls
  sameCalls(a, b, c, d) {
    const x = g(a) == null ? g(b) : g(a);
    const y = g(a) == null ? undefined : g(a).length;
    let n = 0;
    do { if (n++ > 2) break; } while (g(a) ? ((n++, d) && g(b) ? !(n++, d) : (c || g(b))) : b);
    return [x, y, g(a) ?? g(b), g(a)?.length, n].join();
  },
};

for (const name in tests) {
  let out = "";
  for (let i = 0; i < 256; i++) {
    calls = [];
    out += tests[name](values[i & 3], values[(i >> 2) & 3], values[(i >> 4) & 3], values[i >> 6]) + ":" + calls.join() + ";";
  }
  let hash = 0;
  for (let i = 0; i < out.length; i++) hash = (hash * 31 + out.charCodeAt(i)) | 0;
  console.log(name, out.length, hash);
}
