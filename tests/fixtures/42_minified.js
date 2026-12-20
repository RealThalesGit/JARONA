// Shapes from minified (terser-style) bundles, as seen in a real Frida agent.
"use strict";

// `a || b && c` as a condition inside try, with an early return
function check(s, d, hit, miss) {
  try {
    if (s === "x" || (d && s === d)) {
      hit(s);
      return;
    }
  } catch (e) {}
  miss(s);
}
const log = [];
check("x", "", (v) => log.push("hit " + v), (v) => log.push("miss " + v));
check("y", "y", (v) => log.push("hit " + v), (v) => log.push("miss " + v));
check("z", "", (v) => log.push("hit " + v), (v) => log.push("miss " + v));
console.log(log.join(", "));

// a logical value whose operands mix && and !
function claimed(t, a, table) {
  return !!(t && !t.local && a && table[a]);
}
console.log(
  claimed(null, "k", { k: 1 }),
  claimed({ local: true }, "k", { k: 1 }),
  claimed({ local: false }, "", { k: 1 }),
  claimed({}, "k", { k: 1 }),
  claimed({}, "k", {})
);

// a loop whose exit is threaded past the else branch
function mark(list, limit) {
  const seen = {};
  let trimmed = false;
  if (list.length > limit) {
    trimmed = true;
    for (let i = list.length - limit; i < list.length; i++) seen[list[i]] = 1;
  } else {
    for (let i = 0; i < list.length; i++) seen[list[i]] = 2;
  }
  return JSON.stringify(seen) + trimmed;
}
console.log(mark(["a", "b", "c"], 2), mark(["a"], 2));

// try in a then branch whose join is the exit of the enclosing branch
function route(k, n, clip) {
  const out = [];
  if (k === 0) {
    out.push("zero");
  } else {
    if (n >= 1 && n <= 10 && clip && !clip.isNull()) {
      try {
        try {
          out.push("try " + clip.name());
        } catch (e) {}
      } catch (e) {}
    } else if (clip && !clip.isNull()) {
      out.push("other");
    }
  }
  out.push("end");
  return out.join("/");
}
const clip = { isNull: () => false, name: () => "c" };
console.log(route(0, 5, clip), route(1, 5, clip), route(1, 50, clip), route(1, 5, null));
