// Places where the output looked right and did something else.
const out = [];
const log = (...a) => out.push(a.join(" "));
const error = f => { try { f(); return "none"; } catch (e) { return e.name; } };

// parameters: a rest in a pattern, an empty pattern
function restArray(...[a, b = 3]) { return a + b; }
function restObject(x, ...{ length }) { return x + length; }
function empty({}) { return "ok"; }
log(restArray(1), restObject(1, 2, 3), empty(1), error(() => empty(null)));
const [first, , ...[third, ...others]] = [1, 2, 3, 4, 5];
log(first, third, others.length);

// each round of a loop has its own variables
const kept = [];
for (let i = 0; i < 3; kept.push(() => i), ++i) {}
log(kept.map(f => f()).join());
function pair() {
  const p = [];
  for (let x = "one"; p.length < 2; x = "two") p.push(() => x);
  return p.map(f => f()).join();
}
log(pair());

// leaving several statements at once
function outer(list) {
  let n = 0;
  rounds: while (n < 3) {
    n++;
    for (const x of list) {
      try {
        if (x > n) continue rounds;
      } catch (e) {
        log("never");
      }
      n += x;
    }
    return n + "!";
  }
  return n;
}
log(outer([1, 2]), outer([9]));
var steps = 0;
all: while (true) {
  for (const x of [1, 2]) {
    steps += x;
    break all;
  }
  throw new Error("never");
}
log(steps);

// names of functions
const anonymous = (0, function () {});
const { named = function () {}, cover = (0, () => {}) } = {};
log(JSON.stringify(anonymous.name), named.name, JSON.stringify(cover.name));

// classes
const order = [];
const key = k => (order.push(k), k);
class Parts {
  #value = 1;
  get #twice() { return this.#value * 2; }
  set #twice(v) { this.#value = v / 2; }
  static #count = 5;
  static #next() { return ++Parts.#count; }
  [key("a")] = 1;
  static [key("b")] = 2;
  static { let hidden = 1; this.block = hidden; }
  static { this.other = typeof hidden; }
  change() { this.#twice = 10; return this.#twice + this.#value; }
  static next() { return Parts.#next(); }
}
log(new Parts().change(), Parts.next(), order.join(), Parts.block, Parts.other, new Parts().a, Parts.b);

// reads and conversions that throw
log(error(() => { missing; }), error(() => { missing = missing; }), error(() => { +1n; }));
log(error(() => { let x = x + 1; }), error(() => { typeof late; let late; }));
log(error(() => { (class { static [{ toString() { throw new RangeError(); } }]() {} }); }));

// `__proto__`
const proto = { p: 1 };
log(Object.keys({ ["__proto__"]: proto }).length, Object.keys({ __proto__: proto }).length);

// `case null` with variables of the clauses
switch (null) {
  case null:
    let inside = 1;
    var see = () => inside;
  case undefined:
    inside++;
}
log(see(), typeof inside);

// functions in blocks
function block(p) {
  if (p) {
    function f() { return p + 1; }
    p = f();
  }
  return typeof f;
}
log(block(1), block(0));

// asynchronous loops that are left early
const closed = [];
const source = name => ({
  [Symbol.asyncIterator]() { return this; },
  async next() { return { value: 1, done: false }; },
  async return() { closed.push(name); return {}; },
});
async function* leave() {
  for await (const x of source("return")) return x + 1;
}
async function leaveBreak() {
  for await (const x of source("break")) if (x) break;
  return "done";
}
(async () => {
  log((await leave().next()).value, await leaveBreak(), closed.join());
  console.log(out.join("\n"));
})();

// `super` before `super()`, and `new` of an `import()`
{
  class Base { constructor() { console.log("not reached"); } }
  class Key extends Base { constructor() { return super[super()]; } }
  class Put extends Base { constructor() { super.p = super(); } }
  for (const C of [Key, Put]) try { new C(); } catch (e) { console.log(e.name); }
  for (const f of [() => new (import(""))(), () => new (import("").x)(1)]) try { f(); } catch (e) { console.log(e.name); }
}
