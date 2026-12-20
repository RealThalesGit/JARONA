"use strict";
function check(s, d, hit, miss) {
  try {
    if (s === "x" || d && s === d) {
      hit(s);
      return;
    }
  } catch (e) {}
  miss(s);
}
function claimed(t, a, table) {
  return !!(t && !t.local && a && table[a]);
}
function mark(list, limit) {
  const seen = {};
  let trimmed = false;
  if (list.length > limit) {
    trimmed = true;
    for (let i = list.length - limit; i < list.length; i++) {
      seen[list[i]] = 1;
    }
  } else {
    for (let i$1 = 0; i$1 < list.length; i$1++) {
      seen[list[i$1]] = 2;
    }
  }
  return JSON.stringify(seen) + trimmed;
}
function route(k, n, clip) {
  const out = [];
  if (k === 0) {
    out.push("zero");
  } else if (n >= 1 && n <= 10 && clip && !clip.isNull()) {
    try {
      try {
        out.push("try " + clip.name());
      } catch (e) {}
    } catch (e$1) {}
  } else if (clip && !clip.isNull()) {
    out.push("other");
  }
  out.push("end");
  return out.join("/");
}
const log = [];
check("x", "", v => log.push("hit " + v), v => log.push("miss " + v));
check("y", "y", v => log.push("hit " + v), v => log.push("miss " + v));
check("z", "", v => log.push("hit " + v), v => log.push("miss " + v));
console.log(log.join(", "));
console.log(claimed(null, "k", { k: 1 }), claimed({ local: true }, "k", { k: 1 }), claimed({ local: false }, "", { k: 1 }), claimed({}, "k", { k: 1 }), claimed({}, "k", {}));
console.log(mark(["a", "b", "c"], 2), mark(["a"], 2));
const clip = { isNull: () => false, name: () => "c" };
console.log(route(0, 5, clip), route(1, 5, clip), route(1, 50, clip), route(1, 5, null));
