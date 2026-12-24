function str(x) {
  return typeof x + String(x);
}
function* f(x) {
  for (let i = 0; i < 2; i++) {
    out.push(str(x && (yield i)));
  }
}
function* g(x) {
  out.push(str(x ? yield 1 : 2));
  out.push(str(1 + (yield 5)), yield 7);
  return out.push((yield) ?? x);
}
async function* h(x) {
  out.push(str(x && (yield x)));
  for await (const k of [1, 2]) {
    out.push(str((yield k) || k));
  }
}
function* inTry(x) {
  try {
    for (const i of [1, 2]) {
      if (i > x) {
        out.push(str(x && (yield ((u = i) => u)(7))));
      }
    }
  } catch (e) {
    out.push("c");
  }
}
var log = typeof console === "undefined" ? print : console.log;
var out = [];
var o = { x: 1 };
class K {
  *m(c) {
    let i = 3;
    while (i--) {
      out.push(str(this.x && (yield (() => i)())));
      if (yield i) {
        return out.push(yield 9);
      }
    }
  }
}
for (const x of [0, 1]) {
  for (const v of f(x)) {
    out.push(v);
  }
  const it = g(x);
  it.next();
  for (const v of [3, 4, 5, 6]) {
    out.push(JSON.stringify(it.next(v)));
  }
}
const k = new K();
k.x = 1;
const m = k.m();
m.next();
for (const v of [1, 0, 1, 1, 2, 3]) {
  out.push(String(m.next(v).value));
}
(async () => {
  for await (const v of h(2)) {
    out.push(v);
  }
  log(out.join());
})();
for (const x of [0, 1]) {
  for (const v of inTry(x)) {
    out.push(v);
  }
}
