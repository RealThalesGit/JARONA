async function* ticks(n) {
  for (let i = 0; i < n; i++) {
    await null;
    yield i;
  }
}
function* gen() {
  const x = yield 1;
  const y = yield x + 1;
  return x + y;
}
class Range {
  constructor(a, b) {
    this.a = a;
    this.b = b;
    Range.#made++;
  }
  static #made = 0;
  static {
    Range.ready = true;
  }
  *[Symbol.iterator]() {
    for (let i = this.a; i < this.b; i++) {
      yield i;
    }
  }
  static get made() {
    return Range.#made;
  }
  #priv() {
    return "p";
  }
  callPriv() {
    return this.#priv();
  }
}
console.log([...new Range(1, 4)], Range.made, Range.ready, new Range(0, 0).callPriv());
(async () => {
  let s = 0;
  for await (const t of ticks(4)) {
    s += t;
  }
  console.log("ticks", s);
  try {
    await (async () => {
      throw new TypeError("t");
    })();
  } catch (err) {
    console.log(err instanceof TypeError, err.message);
  }
})();
const args = [1, 2, 3];
+/* internal 3 */ undefined + 1;
console.log(Math.max(...args, 0), new Array(...args).length, [...args, ...args].length);
const o2 = { ...{ a: 1 }, b: 2, ...null };
console.log(JSON.stringify(o2));
const it = gen();
it.next();
it.next(5);
console.log(it.next(10));
let w = 0;
while (w < 100) {
  w = w * 2 + 1;
  if (w % 7 === 0) {
    break;
  }
}
console.log(w);
let str = "";
for (const ch of "abc") {
  str = ch + str;
}
console.log(str, "multi\nline", "\u2028".length, "\0".charCodeAt(0));
var counter = 0;
const inc = () => counter++;
inc();
inc();
console.log(counter, (() => this)());
