// what follows a `finally` that does nothing, and code that looks obfuscated
var out = [], o = { x: 0 }, a, b = 2;
function empty(v, n) {
  for (;;) {
    if (++n > 3) break;
    try {
      for (const k in o) {
        if (n) { out.push(k); break; }
      }
      try {} finally { B: {} }
      [o.x, a] = v;
    } finally {}
  }
  const odd = n;
  return (odd < odd ? a : b) + o.x;
}
function tests(n) {
  const got = [];
  while (true) {
    if (!(n-- > (o.x ? 1 : 0) && (!got.length || got.length < 3))) break;
    try { if (n === 2) continue; got.push(n); } finally { got.push("f"); }
  }
  return !(!n || got.length > 9) ? got.join() : "none";
}
print(empty([5, 6], 0), a, out.join(), tests(6), tests(0));
